//! Per-guest and host Prometheus metrics (ADR-021 E14).
//!
//! Pillar: [A] [Z]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests.
//!
//! `GET /metrics` writes Prometheus 0.0.4 text into the HTTP reply buffer.
//! Counters that are stored in milliseconds are formatted as seconds with
//! integer arithmetic only. Soft-float is not used.

use crate::idrac::HealthState;
use crate::mgmt::guest_quota::{self, DiskMeter, Meter};
use core::sync::atomic::{AtomicBool, Ordering};

/// OpenAPI contract path (E12). Firmware matches this exact path.
pub const METRICS_PATH: &str = "/metrics";

/// Prometheus text exposition 0.0.4.
pub const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Body room inside one HTTP reply: [`crate::mgmt::http::HTTP_RESPONSE_CAP`] minus header room.
pub const METRICS_BODY_CAP: usize = crate::mgmt::http::HTTP_RESPONSE_CAP - 384;

const _: () = assert!(METRICS_BODY_CAP == 65_152);

/// Scrape scratch. All-zero `.bss`; never a stack array of this size.
struct SnapCell(core::cell::UnsafeCell<[DiskMeter; guest_quota::METER_DISKS]>);
// SAFETY: `SNAP_LOCK` covers the cell. The management plane scrapes one
// reply at a time; host tests serialize on the same lock.
unsafe impl Sync for SnapCell {}

static SNAP: SnapCell = SnapCell(core::cell::UnsafeCell::new(
    [DiskMeter::EMPTY; guest_quota::METER_DISKS],
));
static SNAP_LOCK: AtomicBool = AtomicBool::new(false);

fn with_snap<R>(f: impl FnOnce(&mut [DiskMeter; guest_quota::METER_DISKS]) -> R) -> R {
    while SNAP_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held.
    let out = unsafe { f(&mut *SNAP.0.get()) };
    SNAP_LOCK.store(false, Ordering::Release);
    out
}

/// Render the exposition into `out`. 0 when `out` is short, so a truncated
/// scrape is never sent.
pub fn render_metrics(out: &mut [u8]) -> usize {
    with_snap(|meters| {
        let mut offs = [0u64; guest_quota::METER_DISKS];
        let listed = crate::mgmt::guest_catalog::meter_disk_offs(&mut offs);
        let n = guest_quota::snapshot_disks(&offs[..listed], meters);
        let mut w = Out::new(out);
        write_host(&mut w, &meters[..n]);
        write_redfish(&mut w);
        write_guests(&mut w, &meters[..n]);
        w.done()
    })
}

fn escaped_bytes(c: u8) -> Option<&'static [u8]> {
    match c {
        b'\\' => Some(b"\\\\"),
        b'"' => Some(b"\\\""),
        b'\n' => Some(b"\\n"),
        _ => None,
    }
}

/// Escape a Prometheus label value: `\` → `\\`, `"` → `\"`, newline → `\n`.
pub fn escape_label(src: &[u8], dst: &mut [u8]) -> usize {
    let mut n = 0usize;
    for &c in src {
        if let Some(extra) = escaped_bytes(c) {
            if n + extra.len() > dst.len() {
                return 0;
            }
            dst[n..n + extra.len()].copy_from_slice(extra);
            n += extra.len();
        } else {
            if n >= dst.len() {
                return 0;
            }
            dst[n] = if (0x20..=0x7e).contains(&c) { c } else { b'_' };
            n += 1;
        }
    }
    n
}

struct Out<'a> {
    buf: &'a mut [u8],
    n: usize,
    ok: bool,
}

impl<'a> Out<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, n: 0, ok: true }
    }

    fn put(&mut self, bytes: &[u8]) {
        if !self.ok {
            return;
        }
        let Some(end) = self.n.checked_add(bytes.len()) else {
            self.ok = false;
            return;
        };
        if end > self.buf.len() {
            self.ok = false;
            return;
        }
        self.buf[self.n..end].copy_from_slice(bytes);
        self.n = end;
    }

    fn put_u64(&mut self, mut v: u64) {
        let mut tmp = [0u8; 20];
        let mut i = 20;
        if v == 0 {
            self.put(b"0");
            return;
        }
        while v > 0 && i > 0 {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        self.put(&tmp[i..]);
    }

    fn put_i64(&mut self, v: i64) {
        if v < 0 {
            self.put(b"-");
            self.put_u64(v.unsigned_abs());
        } else {
            self.put_u64(v as u64);
        }
    }

    /// Milliseconds as seconds with three decimal places. Integer only.
    fn put_ms_secs(&mut self, ms: u64) {
        self.put_u64(ms / 1000);
        self.put(b".");
        let rem = ms % 1000;
        self.put(&[
            b'0' + (rem / 100) as u8,
            b'0' + ((rem / 10) % 10) as u8,
            b'0' + (rem % 10) as u8,
        ]);
    }

    fn family(&mut self, name: &str, help: &str, typ: &str) {
        self.put(b"# HELP ");
        self.put(name.as_bytes());
        self.put(b" ");
        self.put(help.as_bytes());
        self.put(b"\n# TYPE ");
        self.put(name.as_bytes());
        self.put(b" ");
        self.put(typ.as_bytes());
        self.put(b"\n");
    }

    fn sample(&mut self, name: &str) {
        self.put(name.as_bytes());
        self.put(b" ");
    }

    fn labeled2(&mut self, name: &str, k1: &str, v1: &[u8], k2: &str, v2: &[u8]) {
        self.put(name.as_bytes());
        self.put(b"{");
        self.put(k1.as_bytes());
        self.put(b"=\"");
        self.put_escaped(v1);
        self.put(b"\",");
        self.put(k2.as_bytes());
        self.put(b"=\"");
        self.put_escaped(v2);
        self.put(b"\"} ");
    }

    fn labeled1(&mut self, name: &str, k1: &str, v1: &[u8]) {
        self.put(name.as_bytes());
        self.put(b"{");
        self.put(k1.as_bytes());
        self.put(b"=\"");
        self.put_escaped(v1);
        self.put(b"\"} ");
    }

    fn put_escaped(&mut self, src: &[u8]) {
        for &c in src {
            match escaped_bytes(c) {
                Some(bytes) => self.put(bytes),
                None => {
                    let b = if (0x20..=0x7e).contains(&c) { c } else { b'_' };
                    self.put(&[b]);
                }
            }
        }
    }

    fn gauge_u64(&mut self, name: &str, help: &str, v: u64) {
        self.family(name, help, "gauge");
        self.sample(name);
        self.put_u64(v);
        self.put(b"\n");
    }

    fn counter_u64(&mut self, name: &str, help: &str, v: u64) {
        self.family(name, help, "counter");
        self.sample(name);
        self.put_u64(v);
        self.put(b"\n");
    }

    fn done(self) -> usize {
        if self.ok && self.n > 0 && self.buf[self.n - 1] == b'\n' {
            self.n
        } else {
            0
        }
    }
}

fn write_host(w: &mut Out<'_>, meters: &[DiskMeter]) {
    let snap = crate::audit::report::boot_snapshot();
    let ram_mib = crate::idrac::hw_topo::with_topo(|t| t.total_ram_mib);
    let n = meters.len();
    let mut running = 0u64;
    let mut ram_guests = 0u64;
    for m in meters {
        if m.running {
            running += 1;
            ram_guests = ram_guests.saturating_add(guest_ram_bytes(m));
        }
    }
    w.gauge_u64(
        "raynu_host_uptime_seconds",
        "Host uptime in seconds.",
        guest_quota::host_uptime_s(),
    );
    w.gauge_u64(
        "raynu_host_cores_online",
        "Host cores online.",
        crate::arch::host_smp::cores_online() as u64,
    );
    w.gauge_u64(
        "raynu_host_ram_bytes_total",
        "Host RAM in bytes from SMBIOS or SRAT.",
        ram_mib.saturating_mul(1_048_576),
    );
    w.gauge_u64(
        "raynu_host_ram_bytes_guests_allocated",
        "RAM in bytes allocated to running guests.",
        ram_guests,
    );
    w.gauge_u64(
        "raynu_host_guests_defined",
        "Guest disks the catalog lists.",
        n as u64,
    );
    w.gauge_u64(
        "raynu_host_guests_running",
        "Guest disks that are running.",
        running,
    );
    w.counter_u64(
        "raynu_host_audit_events_total",
        "Audit events recorded since boot.",
        u64::from(snap.event_count),
    );
    w.gauge_u64(
        "raynu_host_audit_chain_ok",
        "1 when the audit hash chain verifies.",
        u64::from(snap.chain_ok),
    );
}

fn write_redfish(w: &mut Out<'_>) {
    crate::idrac::redfish_live::with_snapshot(|s| {
        if s.ok {
            w.gauge_u64(
                "raynu_host_power_watts",
                "Chassis power draw in watts.",
                u64::from(s.power.total_watts),
            );
            let tn = (s.thermal.temp_n as usize).min(s.thermal.temps.len());
            if tn > 0 {
                let mut max_c = s.thermal.temps[0].reading_celsius;
                for t in &s.thermal.temps[1..tn] {
                    if t.reading_celsius > max_c {
                        max_c = t.reading_celsius;
                    }
                }
                w.family(
                    "raynu_host_thermal_celsius",
                    "Highest chassis temperature in Celsius.",
                    "gauge",
                );
                w.sample("raynu_host_thermal_celsius");
                w.put_i64(i64::from(max_c));
                w.put(b"\n");
            }
        }
        if s.storage.ok {
            w.family(
                "raynu_storage_vd_bytes",
                "Virtual disk capacity in bytes.",
                "gauge",
            );
            for v in s.storage.vol_rows() {
                let label = vd_label(v.name.as_str(), v.id.as_str());
                w.labeled1("raynu_storage_vd_bytes", "vd", label);
                w.put_u64(v.capacity_bytes);
                w.put(b"\n");
            }
            w.family(
                "raynu_storage_vd_ok",
                "1 when the virtual disk health is OK.",
                "gauge",
            );
            for v in s.storage.vol_rows() {
                let label = vd_label(v.name.as_str(), v.id.as_str());
                w.labeled1("raynu_storage_vd_ok", "vd", label);
                w.put_u64(u64::from(v.health == HealthState::Ok));
                w.put(b"\n");
            }
            w.family(
                "raynu_storage_drive_ok",
                "1 when the drive health is OK.",
                "gauge",
            );
            for d in s.storage.drive_rows() {
                drive_sample(w, "raynu_storage_drive_ok", d);
                w.put_u64(u64::from(d.health == HealthState::Ok));
                w.put(b"\n");
            }
            w.family(
                "raynu_storage_drive_predictive_failure",
                "1 when the drive reports a predicted failure.",
                "gauge",
            );
            for d in s.storage.drive_rows() {
                drive_sample(w, "raynu_storage_drive_predictive_failure", d);
                w.put_u64(u64::from(d.failure_predicted));
                w.put(b"\n");
            }
        }
    });
}

fn vd_label<'a>(name: &'a str, id: &'a str) -> &'a [u8] {
    if !name.is_empty() {
        name.as_bytes()
    } else {
        id.as_bytes()
    }
}

fn drive_sample(w: &mut Out<'_>, name: &str, d: &crate::idrac::redfish_live::DriveRow) {
    let drive = vd_label(d.name.as_str(), d.id.as_str());
    let mut slot = [0u8; 8];
    let sn = match d.slot {
        Some(v) => {
            let mut x = v as u64;
            let mut i = 8;
            if x == 0 {
                slot[0] = b'0';
                1
            } else {
                while x > 0 && i > 0 {
                    i -= 1;
                    slot[i] = b'0' + (x % 10) as u8;
                    x /= 10;
                }
                let n = 8 - i;
                slot.copy_within(i..8, 0);
                n
            }
        }
        None => 0,
    };
    w.labeled2(name, "drive", drive, "slot", &slot[..sn]);
}

fn guest_ram_bytes(m: &DiskMeter) -> u64 {
    let mib = if m.running {
        m.live.get("ram_mib")
    } else {
        let t = m.total.get("ram_mib");
        if t != 0 {
            t
        } else {
            u64::from(crate::mgmt::guest_cpu::ram_mib(m.spare_off))
        }
    };
    mib.saturating_mul(1_048_576)
}

fn guest_label(off: u64, index: usize, buf: &mut [u8; 32]) -> usize {
    if let Some((name, len)) = crate::mgmt::guest_name::copy_name(off) {
        let n = len.min(buf.len()).min(name.len());
        buf[..n].copy_from_slice(&name[..n]);
        return n;
    }
    buf[0] = b'd';
    buf[1] = b'i';
    buf[2] = b's';
    buf[3] = b'k';
    buf[4] = b'-';
    let mut tmp = [0u8; 20];
    let mut v = index as u64;
    let mut i = 20;
    if v == 0 {
        buf[5] = b'0';
        return 6;
    }
    while v > 0 && i > 0 {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    let n = 20 - i;
    buf[5..5 + n].copy_from_slice(&tmp[i..]);
    5 + n
}

fn off_label(off: u64, buf: &mut [u8; 20]) -> usize {
    let mut v = off;
    let mut i = 20;
    if v == 0 {
        buf[0] = b'0';
        return 1;
    }
    while v > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    let n = 20 - i;
    buf.copy_within(i..20, 0);
    n
}

fn write_guests(w: &mut Out<'_>, meters: &[DiskMeter]) {
    let families: [(&str, &str, &str); 17] = [
        ("raynu_guest_up", "1 when the guest is running.", "gauge"),
        ("raynu_guest_vcpus", "Saved vCPU count of the guest.", "gauge"),
        ("raynu_guest_ram_bytes", "Guest RAM in bytes.", "gauge"),
        (
            "raynu_guest_uptime_seconds",
            "Seconds of the current run. 0 when stopped.",
            "gauge",
        ),
        (
            "raynu_guest_cpu_run_seconds_total",
            "Cumulative guest CPU run time in seconds.",
            "counter",
        ),
        (
            "raynu_guest_cpu_throttled_seconds_total",
            "Cumulative guest CPU throttle time in seconds.",
            "counter",
        ),
        (
            "raynu_guest_cpu_throttle_events_total",
            "Guest CPU throttle events.",
            "counter",
        ),
        (
            "raynu_guest_disk_read_bytes_total",
            "Guest disk bytes read.",
            "counter",
        ),
        (
            "raynu_guest_disk_write_bytes_total",
            "Guest disk bytes written.",
            "counter",
        ),
        (
            "raynu_guest_disk_read_ops_total",
            "Guest disk read operations.",
            "counter",
        ),
        (
            "raynu_guest_disk_write_ops_total",
            "Guest disk write operations.",
            "counter",
        ),
        (
            "raynu_guest_disk_throttled_total",
            "Guest disk operations delayed by the quota.",
            "counter",
        ),
        (
            "raynu_guest_net_tx_bytes_total",
            "Guest network bytes transmitted.",
            "counter",
        ),
        (
            "raynu_guest_net_rx_bytes_total",
            "Guest network bytes received.",
            "counter",
        ),
        (
            "raynu_guest_net_tx_packets_total",
            "Guest network packets transmitted.",
            "counter",
        ),
        (
            "raynu_guest_net_rx_packets_total",
            "Guest network packets received.",
            "counter",
        ),
        (
            "raynu_guest_net_throttled_total",
            "Guest network transmits delayed by the quota.",
            "counter",
        ),
    ];
    for (name, help, typ) in families {
        w.family(name, help, typ);
        for (i, m) in meters.iter().enumerate() {
            let off = m.spare_off;
            let mut gbuf = [0u8; 32];
            let gn = guest_label(off, i, &mut gbuf);
            let mut obuf = [0u8; 20];
            let on = off_label(off, &mut obuf);
            w.labeled2(name, "guest", &gbuf[..gn], "off", &obuf[..on]);
            write_guest_value(w, name, off, m);
            w.put(b"\n");
        }
    }
}

fn write_guest_value(w: &mut Out<'_>, name: &str, off: u64, m: &DiskMeter) {
    let total: &Meter = &m.total;
    match name {
        "raynu_guest_up" => w.put_u64(u64::from(m.running)),
        "raynu_guest_vcpus" => w.put_u64(u64::from(crate::mgmt::guest_cpu::count(off))),
        "raynu_guest_ram_bytes" => w.put_u64(guest_ram_bytes(m)),
        "raynu_guest_uptime_seconds" => {
            w.put_u64(if m.running { m.live.get("uptime_s") } else { 0 })
        }
        "raynu_guest_cpu_run_seconds_total" => w.put_ms_secs(total.get("run_ms")),
        "raynu_guest_cpu_throttled_seconds_total" => w.put_ms_secs(total.get("cpu_throttled_ms")),
        "raynu_guest_cpu_throttle_events_total" => w.put_u64(total.get("cpu_throttle_events")),
        "raynu_guest_disk_read_bytes_total" => w.put_u64(total.get("disk_rd_bytes")),
        "raynu_guest_disk_write_bytes_total" => w.put_u64(total.get("disk_wr_bytes")),
        "raynu_guest_disk_read_ops_total" => w.put_u64(total.get("disk_rd_ops")),
        "raynu_guest_disk_write_ops_total" => w.put_u64(total.get("disk_wr_ops")),
        "raynu_guest_disk_throttled_total" => w.put_u64(total.get("disk_throttled")),
        "raynu_guest_net_tx_bytes_total" => w.put_u64(total.get("net_tx_bytes")),
        "raynu_guest_net_rx_bytes_total" => w.put_u64(total.get("net_rx_bytes")),
        "raynu_guest_net_tx_packets_total" => w.put_u64(total.get("net_tx_pkts")),
        "raynu_guest_net_rx_packets_total" => w.put_u64(total.get("net_rx_pkts")),
        "raynu_guest_net_throttled_total" => w.put_u64(total.get("net_throttled")),
        _ => w.put_u64(0),
    }
}

#[cfg(test)]
#[path = "metrics_test.rs"]
mod metrics_test;
