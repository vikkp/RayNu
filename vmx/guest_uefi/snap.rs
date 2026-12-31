//! B16 live-state capture and restore for one paused guest slot.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests over a mock VMCS and mock RAM.
//!
//! Every entry point runs on core 0 from the coexist tick, with no
//! `GuestLock` held. It takes `GuestLock[slot]` for one bounded step and
//! puts back the VMCS, slot, and vCPU that were current.
//!
//! B21 I1–I5: only a paused slot is touched. `freeze_paused_slot` has
//! VMCLEARed each of its VMCSes and left every unit on core 0's queue with
//! no home. This module loads a VMCS only in that state and clears it again.

#[allow(unused_imports)]
use super::*;
use crate::devices::snap_codec::{self, SnapIo, SNAP_REC_HEADER};
use crate::vmx::fields as vf;

/// Low guest RAM image: GPA `[0, 2 GiB)`.
pub const SNAP_LOW_BYTES: u64 = 0x8000_0000;
pub const SNAP_HIGH_GPA: u64 = 0x1_0000_0000;
pub const SNAP_CHUNK: usize = 64 * 1024;
const PAGE: usize = 4096;

/// What must match between a snapshot and the live slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapShape {
    pub ram_bytes: u64,
    pub above4g_bytes: u64,
    pub low_bytes: u64,
    pub vcpus: u8,
    pub up_mask: u8,
    pub windows: bool,
    pub handoff: bool,
    pub firmware: bool,
}

impl SnapShape {
    pub fn image_bytes(&self) -> u64 {
        self.low_bytes + self.above4g_bytes
    }

    /// GPA of byte `off` in the RAM image.
    pub fn gpa_of(&self, off: u64) -> u64 {
        if off < self.low_bytes {
            off
        } else {
            SNAP_HIGH_GPA + (off - self.low_bytes)
        }
    }
}

/// VMCS guest-state fields (Intel SDM Vol. 3C App. B). No host-state field
/// and no host physical pointer is in this list.
pub const SNAP_VMCS_FIELDS: [u64; 62] = [
    vf::GUEST_ES_SELECTOR,
    vf::GUEST_CS_SELECTOR,
    vf::GUEST_SS_SELECTOR,
    vf::GUEST_DS_SELECTOR,
    vf::GUEST_FS_SELECTOR,
    vf::GUEST_GS_SELECTOR,
    vf::GUEST_LDTR_SELECTOR,
    vf::GUEST_TR_SELECTOR,
    vf::GUEST_ES_LIMIT,
    vf::GUEST_CS_LIMIT,
    vf::GUEST_SS_LIMIT,
    vf::GUEST_DS_LIMIT,
    vf::GUEST_FS_LIMIT,
    vf::GUEST_GS_LIMIT,
    vf::GUEST_LDTR_LIMIT,
    vf::GUEST_TR_LIMIT,
    vf::GUEST_GDTR_LIMIT,
    vf::GUEST_IDTR_LIMIT,
    vf::GUEST_ES_ACCESS_RIGHTS,
    vf::GUEST_CS_ACCESS_RIGHTS,
    vf::GUEST_SS_ACCESS_RIGHTS,
    vf::GUEST_DS_ACCESS_RIGHTS,
    vf::GUEST_FS_ACCESS_RIGHTS,
    vf::GUEST_GS_ACCESS_RIGHTS,
    vf::GUEST_LDTR_ACCESS_RIGHTS,
    vf::GUEST_TR_ACCESS_RIGHTS,
    vf::GUEST_ES_BASE,
    vf::GUEST_CS_BASE,
    vf::GUEST_SS_BASE,
    vf::GUEST_DS_BASE,
    vf::GUEST_FS_BASE,
    vf::GUEST_GS_BASE,
    vf::GUEST_LDTR_BASE,
    vf::GUEST_TR_BASE,
    vf::GUEST_GDTR_BASE,
    vf::GUEST_IDTR_BASE,
    vf::GUEST_IA32_DEBUGCTL,
    vf::GUEST_IA32_PAT,
    vf::GUEST_IA32_EFER,
    vf::GUEST_IA32_SYSENTER_CS,
    vf::GUEST_IA32_SYSENTER_ESP,
    vf::GUEST_IA32_SYSENTER_EIP,
    vf::GUEST_INTERRUPTIBILITY_STATE,
    vf::GUEST_ACTIVITY_STATE,
    vf::GUEST_CR0,
    vf::GUEST_CR3,
    vf::GUEST_CR4,
    vf::CR0_READ_SHADOW,
    vf::CR4_READ_SHADOW,
    vf::GUEST_DR7,
    vf::GUEST_RSP,
    vf::GUEST_RIP,
    vf::GUEST_RFLAGS,
    vf::GUEST_PENDING_DBG_EXCEPTIONS,
    // Controls the exit path changes while the guest runs.
    vf::EXCEPTION_BITMAP,
    vf::VM_ENTRY_INTERRUPTION_INFO,
    vf::VM_ENTRY_EXCEPTION_ERROR_CODE,
    vf::TPR_THRESHOLD,
    vf::GUEST_INTR_STATUS,
    vf::VM_ENTRY_CONTROLS,
    vf::PRIMARY_PROC_BASED_VM_EXEC_CONTROL,
    vf::SECONDARY_VM_EXEC_CONTROL,
];

const WINDOW_BIT: u64 = vf::CPU_BASED_INTERRUPT_WINDOW_EXITING as u64;
const IA32E_BIT: u64 = vf::VM_ENTRY_IA32E_MODE as u64;

fn field_ix(enc: u64) -> usize {
    SNAP_VMCS_FIELDS.iter().position(|&f| f == enc).unwrap_or(0)
}

/// Bits of a control field a restore may change. The rest must equal the
/// live VMCS, so a record cannot turn off EPT, exiting, or isolation.
fn mutable_bits(enc: u64) -> u64 {
    match enc {
        vf::VM_ENTRY_CONTROLS => IA32E_BIT,
        vf::PRIMARY_PROC_BASED_VM_EXEC_CONTROL => WINDOW_BIT,
        vf::SECONDARY_VM_EXEC_CONTROL => 0,
        _ => u64::MAX,
    }
}

/// VM-entry interruption info this hypervisor itself can have queued:
/// an external interrupt, an NMI, or a hardware exception.
pub fn snap_entry_info_ok(info: u64) -> bool {
    if info & (1 << 31) == 0 {
        return info >> 32 == 0;
    }
    if info & !0x8000_0FFF != 0 {
        return false;
    }
    let vec = (info & 0xFF) as u32;
    match (info >> 8) & 7 {
        0 => crate::sched::interrupt::prepare_external_inject(vec).is_ok_and(|i| u64::from(i) == info),
        2 => info == u64::from(guest_uefi_nmi_entry_info()),
        3 => vec < 32,
        _ => false,
    }
}

fn field_ok(enc: u64, v: u64, live: u64) -> bool {
    let keep = !mutable_bits(enc);
    if (v ^ live) & keep != 0 {
        return false;
    }
    match enc {
        // CR4.VMXE is fixed-1 in VMX operation (SDM Vol. 3C §24.8).
        vf::GUEST_CR4 => v & GUEST_UEFI_CR4_VMXE == live & GUEST_UEFI_CR4_VMXE,
        vf::EXCEPTION_BITMAP => {
            v & !(u64::from(guest_uefi_linux_exception_bitmap()) | GUEST_UEFI_EXC_BITMAP_PF | live) == 0
        }
        vf::VM_ENTRY_INTERRUPTION_INFO => snap_entry_info_ok(v),
        _ => match (enc >> 13) & 3 {
            0 => v >> 16 == 0,
            2 => v >> 32 == 0,
            _ => true,
        },
    }
}

type VmcsImage = [u64; SNAP_VMCS_FIELDS.len()];

/// Access to one vCPU's VMCS. `with` loads it, runs `f`, and clears it.
trait VmcsPort {
    fn with(&mut self, s: usize, v: usize, f: &mut dyn FnMut(&mut dyn VmcsIo) -> bool) -> bool;
}

trait VmcsIo {
    fn read(&mut self, enc: u64) -> Option<u64>;
    fn write(&mut self, enc: u64, val: u64) -> bool;
}

fn read_image(io: &mut dyn VmcsIo, img: &mut VmcsImage) -> bool {
    for (i, &enc) in SNAP_VMCS_FIELDS.iter().enumerate() {
        match io.read(enc) {
            Some(v) => img[i] = v,
            // Optional on CPUs without APICv or TPR shadow.
            None if enc == vf::GUEST_INTR_STATUS || enc == vf::TPR_THRESHOLD => img[i] = 0,
            None => return false,
        }
    }
    true
}

fn write_image(io: &mut dyn VmcsIo, img: &VmcsImage, live: &VmcsImage, apicv: bool) -> bool {
    for (i, &enc) in SNAP_VMCS_FIELDS.iter().enumerate() {
        let keep = !mutable_bits(enc);
        let v = (live[i] & keep) | (img[i] & !keep);
        match enc {
            vf::SECONDARY_VM_EXEC_CONTROL => {}
            vf::GUEST_INTR_STATUS => {
                if apicv && !io.write(enc, v) {
                    return false;
                }
            }
            vf::TPR_THRESHOLD => {
                if v != live[i] {
                    let _ = io.write(enc, v & 0xF);
                }
            }
            _ => {
                if !io.write(enc, v) {
                    return false;
                }
            }
        }
    }
    true
}

fn image_ok(img: &VmcsImage, live: &VmcsImage) -> bool {
    SNAP_VMCS_FIELDS
        .iter()
        .enumerate()
        .all(|(i, &enc)| field_ok(enc, img[i], live[i]))
}

#[cfg(target_os = "uefi")]
mod hw {
    use super::*;
    use crate::arch::host_smp;

    pub(super) struct Port;
    struct Live;

    impl VmcsIo for Live {
        fn read(&mut self, enc: u64) -> Option<u64> {
            // SAFETY: VMX root; `Port::with` made this VMCS current.
            // KANI-TARGET: snapshot VMREAD (outside Proven Core).
            unsafe { ops::vmread(enc).ok() }
        }
        fn write(&mut self, enc: u64, val: u64) -> bool {
            // SAFETY: as `read`. `enc` comes from `SNAP_VMCS_FIELDS`.
            // KANI-TARGET: snapshot VMWRITE (outside Proven Core).
            unsafe { ops::vmwrite(enc, val).is_ok() }
        }
    }

    impl VmcsPort for Port {
        fn with(&mut self, s: usize, v: usize, f: &mut dyn FnMut(&mut dyn VmcsIo) -> bool) -> bool {
            let u = slot::unit(s, v);
            if host_smp::home_of(u) != host_smp::NO_CORE as usize || host_smp::assigned(u) != 0 {
                return false;
            }
            // SAFETY: core 0 in VMX root holds GuestLock[s]. The slot is
            // paused, so this VMCS is cleared and no core owns it (I2/I3).
            // KANI-TARGET: snapshot VMCS load (outside Proven Core).
            unsafe {
                let vmcs = *SAVED_VMCS.p_at(s, v);
                if vmcs == 0 || ops::vmptrld(vmcs).is_err() {
                    return false;
                }
                let ok = f(&mut Live);
                let cleared = ops::vmclear(vmcs).is_ok();
                crate::vmx::vmcs::live_on_vmclear(s, v);
                AP_NEEDS_LAUNCH.at(s, v).store(true, Ordering::Release);
                ok && cleared
            }
        }
    }

    /// Run `f` under `GuestLock[s]` with `s` current, then restore the
    /// VMCS another guest's exit handler on this core was using.
    pub(super) fn locked<R>(s: usize, f: impl FnOnce() -> R) -> Option<R> {
        if !can_enter() {
            return None;
        }
        // SAFETY: VMX root on core 0. The caller checked that a guest is on.
        // KANI-TARGET: snapshot VMPTRST (outside Proven Core).
        let prev = unsafe { ops::vmptrst() }.unwrap_or(u64::MAX);
        host_smp::acquire_guest(s);
        let out = slot::with_vcpu(s, 0, || {
            if crate::mgmt::guest_pause::is_paused(s) && slot::is_on(s) {
                Some(f())
            } else {
                None
            }
        });
        host_smp::release_guest(s);
        if prev != u64::MAX {
            // SAFETY: `prev` was current on this core and was not cleared.
            // KANI-TARGET: snapshot VMPTRLD restore (outside Proven Core).
            unsafe {
                let _ = ops::vmptrld(prev);
            }
        }
        out
    }

    pub(super) fn can_enter() -> bool {
        host_smp::on_core0() && host_smp::held_slot(0).is_none() && slot::on_count() > 0
    }
}

#[cfg(not(target_os = "uefi"))]
mod hw {
    use super::*;

    pub(super) struct Port;

    struct Mock {
        s: usize,
        v: usize,
    }

    /// Host stand-in for each vCPU's VMCS.
    static MOCK_VMCS: PerVcpuCell<VmcsImage> = per_vcpu_cell!([0; SNAP_VMCS_FIELDS.len()]);

    pub(super) fn mock_reset(s: usize) {
        for v in 0..slot::MAX_VCPUS {
            let mut img = [0u64; SNAP_VMCS_FIELDS.len()];
            img[field_ix(vf::GUEST_CR4)] = GUEST_UEFI_CR4_HOST_OWNED | 0x20;
            img[field_ix(vf::GUEST_CR0)] = 0x8005_0033;
            img[field_ix(vf::GUEST_IA32_EFER)] = 0xD01;
            img[field_ix(vf::VM_ENTRY_CONTROLS)] = 0x93FF;
            img[field_ix(vf::PRIMARY_PROC_BASED_VM_EXEC_CONTROL)] = 0x9400_6188;
            img[field_ix(vf::SECONDARY_VM_EXEC_CONTROL)] = 0x82;
            img[field_ix(vf::GUEST_RFLAGS)] = 0x202;
            img[field_ix(vf::EXCEPTION_BITMAP)] = u64::from(guest_uefi_linux_exception_bitmap());
            // SAFETY: serialized host test.
            unsafe { *MOCK_VMCS.p_at(s, v) = img };
        }
    }

    impl VmcsIo for Mock {
        fn read(&mut self, enc: u64) -> Option<u64> {
            // SAFETY: serialized host test.
            Some(unsafe { (*MOCK_VMCS.p_at(self.s, self.v))[field_ix(enc)] })
        }
        fn write(&mut self, enc: u64, val: u64) -> bool {
            // SAFETY: serialized host test.
            unsafe { (*MOCK_VMCS.p_at(self.s, self.v))[field_ix(enc)] = val };
            true
        }
    }

    impl VmcsPort for Port {
        fn with(&mut self, s: usize, v: usize, f: &mut dyn FnMut(&mut dyn VmcsIo) -> bool) -> bool {
            f(&mut Mock { s, v })
        }
    }

    pub(super) fn locked<R>(s: usize, f: impl FnOnce() -> R) -> Option<R> {
        if !can_enter() {
            return None;
        }
        slot::with_vcpu(s, 0, || {
            if crate::mgmt::guest_pause::is_paused(s) && slot::is_on(s) {
                Some(f())
            } else {
                None
            }
        })
    }

    pub(super) fn can_enter() -> bool {
        !MOCK_BLOCKED.load(Ordering::Acquire)
    }

    pub(super) static MOCK_BLOCKED: AtomicBool = AtomicBool::new(false);
}

/// False when this tick cannot take a `GuestLock`. The caller retries later.
pub fn snap_can_enter() -> bool {
    hw::can_enter()
}

/// The OS owns `s`: firmware handed off and RayNu-F is not running.
pub fn snap_os_ready(s: usize) -> bool {
    s < slot::MAX_GUESTS
        && slot::is_on(s)
        && !slot_in_firmware_phase(s)
        && slot::with_slot(s, || raynu_f_os_handoff() && !raynu_f_running())
}

fn low_bytes() -> u64 {
    #[cfg(target_os = "uefi")]
    {
        SNAP_LOW_BYTES
    }
    #[cfg(not(target_os = "uefi"))]
    {
        mock::LOW
    }
}

/// Shape of `s`. Atomics only, so a REST handler may ask.
pub fn snap_shape(s: usize) -> SnapShape {
    slot::with_slot(s, || SnapShape {
        ram_bytes: GUEST_RAM_BYTES.load(Ordering::Acquire),
        above4g_bytes: ABOVE4G_BYTES.load(Ordering::Acquire),
        low_bytes: low_bytes(),
        vcpus: slot::vcpus_of(s) as u8,
        up_mask: slot::up_mask(s),
        windows: crate::devices::guest_hyperv::enabled(),
        handoff: raynu_f_os_handoff(),
        firmware: raynu_f_running(),
    })
}

/// Harvest finished block I/O of paused slot `s`. Returns what is still in
/// flight, or `None` when the slot cannot be entered now.
pub fn snap_drain(s: usize) -> Option<u32> {
    hw::locked(s, || {
        #[cfg(target_os = "uefi")]
        {
            let _ = crate::devices::guest_nvme::poll_completions(&guest_uefi_gpa_to_hpa);
            let _ = crate::devices::guest_virtio_blk::poll_completions(&guest_uefi_gpa_to_hpa);
        }
        #[cfg(not(target_os = "uefi"))]
        let extra = mock::drain();
        #[cfg(target_os = "uefi")]
        let extra = 0;
        extra
            + crate::devices::guest_nvme::inflight_count(s)
            + crate::devices::guest_virtio_blk::inflight_count(s)
    })
}

/// Bytes of low RAM backed by report-RAM frames. Two slots built with
/// different amounts gave their guests different memory maps.
fn backed_low_bytes() -> u64 {
    let n = REPORT_RAM_HPA
        .iter()
        .zip(REPORT_RAM_GPA.iter())
        .filter(|(h, g)| h.load(Ordering::Acquire) != 0 && g.load(Ordering::Acquire) != u64::MAX)
        .count();
    n as u64 * GUEST_UEFI_REPORT_RAM_PAGE
}

/// VMCS images of every up vCPU, read before a walk and written after it.
struct Images {
    live: [VmcsImage; slot::MAX_VCPUS],
    next: [VmcsImage; slot::MAX_VCPUS],
}

fn load_images(s: usize) -> Option<Images> {
    let mut imgs = Images {
        live: [[0; SNAP_VMCS_FIELDS.len()]; slot::MAX_VCPUS],
        next: [[0; SNAP_VMCS_FIELDS.len()]; slot::MAX_VCPUS],
    };
    for v in 0..slot::MAX_VCPUS {
        if slot::vcpu_up(s, v) {
            let img = &mut imgs.live[v];
            if !hw::Port.with(s, v, &mut |io| read_image(io, img)) {
                return None;
            }
        }
    }
    imgs.next = imgs.live;
    Some(imgs)
}

const VMX_TAG: &[u8; 4] = b"VMXS";

fn walk_vmx(io: &mut SnapIo<'_>, imgs: &mut Images) {
    use snap_codec::snap_a;
    let s = slot::current();
    io.same(GUEST_RAM_BYTES.load(Ordering::Acquire));
    io.same(ABOVE4G_BYTES.load(Ordering::Acquire));
    io.same(backed_low_bytes());
    io.same(slot::up_mask(s));
    io.same(raynu_f_os_handoff());
    io.same(raynu_f_running());
    // The NVMe serial and NGUID carry the slot number.
    io.same(if crate::devices::guest_nvme::enabled() { s as u8 } else { 0xFF });
    for v in 0..slot::MAX_VCPUS {
        let up = slot::vcpu_up(s, v);
        io.av8(AP_STATE.at(s, v), |st| {
            st <= AP_RUNNING && (v == 0 || (st == AP_RUNNING) == up)
        });
        if up {
            let img = io.val(imgs.live[v]);
            io.require(image_ok(&img, &imgs.live[v]));
            if io.loading() {
                imgs.next[v] = img;
            }
        }
        io.av32(REINJECT_INFO.at(s, v), |i| snap_entry_info_ok(u64::from(i)));
        snap_a!(io, AP_SAW_EXIT.at(s, v), AP_SAW_LONG.at(s, v));
        #[cfg(target_os = "uefi")]
        snap_a!(io, PF_LINUX_CR2.at(s, v), LINUX_EXC_INJECT.at(s, v));
        if io.loading() {
            LAST_PREEMPT_RIP.at(s, v).store(u64::MAX, Ordering::Release);
            PREEMPT_SAME_RIP.at(s, v).store(0, Ordering::Release);
            PREEMPT_UART_PACED.at(s, v).store(false, Ordering::Release);
            LAPIC_WAKE_PACE.at(s, v).store(false, Ordering::Release);
            UART_PACE_EXIT.at(s, v).store(false, Ordering::Release);
            PREEMPT_TICK_TAKEN.at(s, v).store(false, Ordering::Release);
            MMIO_INSN_LEN.at(s, v).store(0, Ordering::Release);
        }
    }
    snap_a!(
        io,
        LINUX_EFER_NX_HOLD,
        PREEMPT_NOMINAL_DUE_TSC,
        UART_LCR_COM1,
        UART_LCR_COM2,
        GUEST_MTRR_DEF,
        GUEST_MTRR_VAR,
        GUEST_MTRR_FIXED,
        GUEST_MISC_ENABLE,
    );
    let share = io.val(crate::boot::serial::linux_earlycon_share());
    let high = io.val(crate::boot::serial::linux_high_half());
    if io.loading() {
        crate::boot::serial::set_linux_earlycon_share(share);
        crate::boot::serial::set_linux_high_half(high);
        // Host-TSC pacing stamps from another boot mean nothing here.
        LAST_HPET_TSC.store(0, Ordering::Release);
    }
    #[cfg(target_os = "uefi")]
    {
        snap_a!(
            io,
            PF_LINUX_DELIVER,
            LINUX_HV_SCAN_BUMP,
            LINUX_DELAY_LOOP_SKIP,
            LAST_EFER,
        );
        if io.loading() {
            LINUX_PIT_RESUME_TSC.store(0, Ordering::Release);
        }
        // SAFETY: GuestLock[s] is held and the slot is paused.
        // KANI-TARGET: snapshot runtime-service latches (outside Proven Core).
        let st = unsafe { &mut *RAYNU_F_STATE.p() };
        snap_codec::snap_f!(io, st.virtual_mode, st.high_monotonic_count);
        // The sink counter never steps backward on its own (ADR-025).
        let sink = SINK_HPA.load(Ordering::Acquire);
        io.same(sink != 0);
        if sink != 0 {
            let at = sink + crate::devices::guest_platform::HPET_SINK_OFF as u64;
            // SAFETY: the 1 KiB HPET block inside this slot's exclusive
            // 2 MiB sink. GuestLock[s] is held.
            // KANI-TARGET: snapshot HPET sink copy (outside Proven Core).
            io.bytes(unsafe { core::slice::from_raw_parts_mut(at as *mut u8, 1024) });
        }
    }
}

type SaveFn = fn(&mut [u8]) -> Option<usize>;
type LoadFn = fn(&[u8]) -> bool;

/// Per-slot sections after the VMCS record. The IRQ chip goes before the
/// local APIC so the EOI bitmap generation is settled first.
const SECTIONS: [(SaveFn, LoadFn, LoadFn); 11] = {
    macro_rules! sec {
        ($m:path) => {{
            use $m as m;
            (m::snapshot_save as SaveFn, m::snapshot_check as LoadFn, m::snapshot_restore as LoadFn)
        }};
    }
    [
        sec!(guest_sched),
        sec!(crate::devices::guest_irq),
        sec!(crate::devices::lapic_virt),
        sec!(crate::devices::guest_platform),
        sec!(crate::devices::guest_uart),
        sec!(crate::devices::guest_virtio_blk),
        sec!(crate::devices::guest_virtio_net),
        sec!(crate::devices::guest_nvme),
        sec!(crate::devices::guest_e1000e),
        sec!(crate::devices::guest_hyperv),
        sec!(crate::devices::ide_cdrom),
    ]
};

/// Number of records [`snap_capture`] writes.
pub const SNAP_SECTIONS: u32 = SECTIONS.len() as u32 + 1;

/// Serialize the paused slot's CPU and device state into `out`.
pub fn snap_capture(s: usize, out: &mut [u8]) -> Option<usize> {
    hw::locked(s, || {
        let mut imgs = load_images(s)?;
        let mut n = snap_codec::save(VMX_TAG, out, |io| walk_vmx(io, &mut imgs))?;
        for (save, _, _) in SECTIONS {
            n += save(&mut out[n..])?;
        }
        // Never commit a record this machine would refuse to restore.
        walk_all(&out[..n], &mut imgs, false).then_some(n)
    })
    .flatten()
}

fn next_record(buf: &[u8]) -> Option<(&[u8], &[u8])> {
    let h = buf.get(..SNAP_REC_HEADER)?;
    let len = u32::from_le_bytes([h[8], h[9], h[10], h[11]]) as usize;
    let end = SNAP_REC_HEADER.checked_add(len)?;
    (end <= buf.len()).then(|| buf.split_at(end))
}

fn walk_all(buf: &[u8], imgs: &mut Images, apply: bool) -> bool {
    let Some((first, mut rest)) = next_record(buf) else {
        return false;
    };
    let walk = |io: &mut SnapIo<'_>| walk_vmx(io, imgs);
    let ok = if apply {
        snap_codec::restore(VMX_TAG, first, walk)
    } else {
        snap_codec::check(VMX_TAG, first, walk)
    };
    if !ok {
        note_refused(first);
        return false;
    }
    for (_, check, restore) in SECTIONS {
        let Some((rec, tail)) = next_record(rest) else {
            return false;
        };
        if !(if apply { restore(rec) } else { check(rec) }) {
            note_refused(rec);
            return false;
        }
        rest = tail;
    }
    rest.is_empty()
}

fn note_refused(rec: &[u8]) {
    #[cfg(target_os = "uefi")]
    {
        serial::write_str_nowait("boot: B16 snap state refused ");
        serial::write_line_nowait(core::str::from_utf8(&rec[..4]).unwrap_or("?"));
    }
    #[cfg(test)]
    eprintln!("snap state refused {}", String::from_utf8_lossy(&rec[..4]));
    let _ = rec;
}

/// True when `buf` would restore into paused slot `s`. Changes nothing.
pub fn snap_check(s: usize, buf: &[u8]) -> Option<bool> {
    hw::locked(s, || load_images(s).is_some_and(|mut imgs| walk_all(buf, &mut imgs, false)))
}

/// Restore `buf` into paused slot `s`, then the B10 clock pair so the
/// guest TSC continues from the snapshot instant on resume.
pub fn snap_apply(s: usize, buf: &[u8], pause_tsc: u64, tsc_offset: u64) -> Option<bool> {
    hw::locked(s, || {
        let Some(mut imgs) = load_images(s) else {
            return false;
        };
        if !walk_all(buf, &mut imgs, false) || !walk_all(buf, &mut imgs, true) {
            return false;
        }
        for v in 0..slot::MAX_VCPUS {
            if !slot::vcpu_up(s, v) {
                continue;
            }
            #[cfg(target_os = "uefi")]
            if apicv_on(s, v) {
                let gis = field_ix(vf::GUEST_INTR_STATUS);
                imgs.next[v][gis] = u64::from(crate::devices::lapic_virt::guest_intr_status_seed(s, v));
            }
            let apicv = apicv_on(s, v);
            let (img, live) = (&imgs.next[v], &imgs.live[v]);
            if !hw::Port.with(s, v, &mut |io| write_image(io, img, live, apicv)) {
                return false;
            }
        }
        crate::mgmt::guest_pause::PAUSE_TSC.of(s).store(pause_tsc, Ordering::Release);
        crate::mgmt::guest_pause::TSC_OFFSET_ACCUM
            .of(s)
            .store(tsc_offset, Ordering::Release);
        #[cfg(target_os = "uefi")]
        if bars_outside_ram() {
            // SAFETY: GuestLock[s] is held; every BAR is in the PCI hole.
            // KANI-TARGET: snapshot BAR re-trap (outside Proven Core).
            unsafe { ept_trap_programmed_virtio_bars() };
        }
        true
    })
}

fn apicv_on(s: usize, v: usize) -> bool {
    crate::devices::lapic_virt::apicv_active_for(s, v)
}

/// Every programmed BAR lies in the 2–4 GiB hole, clear of the framebuffer.
#[cfg(target_os = "uefi")]
fn bars_outside_ram() -> bool {
    let hole = |b: u64| b == 0 || ((SNAP_LOW_BYTES..0xE000_0000).contains(&b) || (0xF000_0000..0xFFC0_0000).contains(&b));
    use crate::devices::*;
    guest_virtio_blk::mmio_programmed_bar_gpas().into_iter().all(hole)
        && [guest_virtio_net::bar_gpa(), guest_nvme::bar_gpa(), guest_e1000e::bar0_gpa(), guest_e1000e::bar3_gpa()]
            .into_iter()
            .flatten()
            .all(hole)
}

/// HPA backing `gpa` in the current slot. Never maps a new frame.
pub fn snap_gpa_to_hpa(gpa: u64) -> Option<u64> {
    #[cfg(not(target_os = "uefi"))]
    {
        mock::translate(gpa)
    }
    #[cfg(target_os = "uefi")]
    {
        if gpa < GUEST_UEFI_LOW_RAM_BYTES {
            let hpa = RAM_HPA.load(Ordering::Acquire);
            return (hpa != 0).then(|| hpa + gpa);
        }
        if gpa < SNAP_LOW_BYTES {
            // Pre-mapped frames sit at their own index; look there first.
            let i = ((gpa - GUEST_UEFI_LOW_RAM_BYTES) / GUEST_UEFI_REPORT_RAM_PAGE) as usize;
            let key = guest_uefi_report_ram_gpa_2m(gpa);
            let base = if i < REPORT_RAM_ARRAY && REPORT_RAM_GPA[i].load(Ordering::Acquire) == key {
                REPORT_RAM_HPA[i].load(Ordering::Acquire)
            } else {
                report_ram_hpa_lookup(gpa)
            };
            return (base != 0).then(|| base + guest_uefi_report_ram_page_off(gpa));
        }
        let above = ABOVE4G_BYTES.load(Ordering::Acquire);
        let hpa = ABOVE4G_HPA.load(Ordering::Acquire);
        (hpa != 0 && gpa >= SNAP_HIGH_GPA && gpa - SNAP_HIGH_GPA < above)
            .then(|| hpa + (gpa - SNAP_HIGH_GPA))
    }
}

fn chunk_ok(shape: &SnapShape, off: u64, len: usize) -> bool {
    len <= SNAP_CHUNK
        && len % PAGE == 0
        && off % PAGE as u64 == 0
        && off.checked_add(len as u64).is_some_and(|e| e <= shape.image_bytes())
}

/// Copy up to 64 KiB of guest RAM at image offset `off`. Holes read as zero.
pub fn snap_copy_out(shape: &SnapShape, off: u64, buf: &mut [u8], xlate: impl Fn(u64) -> Option<u64>) -> bool {
    if !chunk_ok(shape, off, buf.len()) {
        return false;
    }
    for (i, page) in buf.chunks_exact_mut(PAGE).enumerate() {
        match xlate(shape.gpa_of(off + (i * PAGE) as u64)) {
            // SAFETY: `xlate` returned a mapped 4 KiB frame of this slot.
            // KANI-TARGET: snapshot RAM read (outside Proven Core).
            Some(hpa) => unsafe {
                core::ptr::copy_nonoverlapping(hpa as *const u8, page.as_mut_ptr(), PAGE)
            },
            None => page.fill(0),
        }
    }
    true
}

/// Copy up to 64 KiB back into guest RAM. Bytes for holes are dropped.
pub fn snap_copy_in(shape: &SnapShape, off: u64, buf: &[u8], xlate: impl Fn(u64) -> Option<u64>) -> bool {
    if !chunk_ok(shape, off, buf.len()) {
        return false;
    }
    for (i, page) in buf.chunks_exact(PAGE).enumerate() {
        if let Some(hpa) = xlate(shape.gpa_of(off + (i * PAGE) as u64)) {
            // SAFETY: `xlate` returned an exclusive 4 KiB frame of this
            // paused slot (ADR-004).
            // KANI-TARGET: snapshot RAM write (outside Proven Core).
            unsafe { core::ptr::copy_nonoverlapping(page.as_ptr(), hpa as *mut u8, PAGE) };
        }
    }
    true
}

pub fn snap_read_ram(s: usize, shape: &SnapShape, off: u64, buf: &mut [u8]) -> Option<bool> {
    hw::locked(s, || snap_copy_out(shape, off, buf, snap_gpa_to_hpa))
}

pub fn snap_write_ram(s: usize, shape: &SnapShape, off: u64, buf: &[u8]) -> Option<bool> {
    hw::locked(s, || snap_copy_in(shape, off, buf, snap_gpa_to_hpa))
}

/// Drop cached translations after guest RAM and state were replaced. Each
/// vCPU also runs INVVPID on its next VMLAUNCH.
pub fn snap_flush_tlb(s: usize) -> Option<()> {
    hw::locked(s, || {
        #[cfg(target_os = "uefi")]
        // SAFETY: VMX root on core 0 with GuestLock[s] held.
        // KANI-TARGET: snapshot INVEPT (outside Proven Core).
        unsafe {
            crate::arch::host_smp::invept_everywhere();
            crate::arch::host_smp::invvpid_shootdown(s, slot::MAX_VCPUS, 0xFF);
        }
        #[cfg(not(target_os = "uefi"))]
        {
            mock::FLUSHES.fetch_add(1, Ordering::AcqRel);
            let offset = crate::mgmt::guest_pause::TSC_OFFSET_ACCUM.of(s).load(Ordering::Acquire);
            mock::OFFSET_AT_FLUSH.store(offset, Ordering::Release);
        }
    })
}

#[cfg(not(target_os = "uefi"))]
mod mock {
    use super::*;

    pub(super) const LOW: u64 = 1024 * 1024;
    pub(super) const HIGH: u64 = 512 * 1024;
    /// One unmapped 64 KiB hole inside the low range.
    pub(super) const HOLE: u64 = 256 * 1024;
    const BYTES: usize = (LOW + HIGH) as usize;

    static RAM: PerGuestCell<[u8; BYTES]> = per_guest_cell!([0; BYTES]);
    pub(super) static INFLIGHT: AtomicU32 = AtomicU32::new(0);
    pub(super) static HOLD: AtomicBool = AtomicBool::new(false);
    pub(super) static FLUSHES: AtomicU32 = AtomicU32::new(0);
    pub(super) static OFFSET_AT_FLUSH: AtomicU64 = AtomicU64::new(0);

    pub(super) fn translate(gpa: u64) -> Option<u64> {
        let base = RAM.p() as u64;
        if gpa < LOW {
            if (HOLE..HOLE + SNAP_CHUNK as u64).contains(&gpa) {
                return None;
            }
            return Some(base + gpa);
        }
        let above = ABOVE4G_BYTES.load(Ordering::Acquire).min(HIGH);
        (gpa >= SNAP_HIGH_GPA && gpa - SNAP_HIGH_GPA < above).then(|| base + LOW + (gpa - SNAP_HIGH_GPA))
    }

    pub(super) fn drain() -> u32 {
        let n = INFLIGHT.load(Ordering::Acquire);
        if n > 0 && !HOLD.load(Ordering::Acquire) {
            INFLIGHT.store(n - 1, Ordering::Release);
            return n - 1;
        }
        n
    }
}

/// Host stand-ins for a running guest.
#[cfg(test)]
pub mod snap_mock {
    use super::*;
    pub const HIGH: u64 = mock::HIGH;
    pub const HOLE: u64 = mock::HOLE;
    pub const LOW: u64 = mock::LOW;

    /// Bring `s` up as a guest past firmware.
    pub fn boot(s: usize, vcpus: usize, high: bool) {
        slot::set_on(s, true);
        hw::mock_reset(s);
        note_firmware_phase(s, false);
        slot::with_slot(s, || {
            slot::set_vcpus(vcpus);
            GUEST_RAM_BYTES.store(LOW + if high { HIGH } else { 0 }, Ordering::Release);
            ABOVE4G_BYTES.store(if high { HIGH } else { 0 }, Ordering::Release);
            RAYNU_F_LINUX_HANDOFF.store(true, Ordering::Release);
            RAYNU_F_MODE.store(false, Ordering::Release);
            for v in 0..slot::MAX_VCPUS {
                let up = v > 0 && v < vcpus;
                AP_STATE.at(s, v).store(if up { AP_RUNNING } else { AP_OFF }, Ordering::Release);
                if up {
                    slot::set_vcpu_up(s, v, true);
                }
            }
        });
    }

    pub fn halt(s: usize) {
        slot::set_on(s, false);
        note_firmware_phase(s, false);
        slot::with_slot(s, || {
            slot::set_vcpus(1);
            GUEST_RAM_BYTES.store(SNAP_LOW_BYTES, Ordering::Release);
            ABOVE4G_BYTES.store(0, Ordering::Release);
            RAYNU_F_LINUX_HANDOFF.store(false, Ordering::Release);
            RAYNU_F_MODE.store(false, Ordering::Release);
            for v in 0..slot::MAX_VCPUS {
                AP_STATE.at(s, v).store(AP_OFF, Ordering::Release);
            }
        });
        mock::INFLIGHT.store(0, Ordering::Release);
        mock::HOLD.store(false, Ordering::Release);
        hw::MOCK_BLOCKED.store(false, Ordering::Release);
    }

    pub fn set_handoff(s: usize, on: bool) {
        RAYNU_F_LINUX_HANDOFF.of(s).store(on, Ordering::Release);
    }

    pub fn set_inflight(n: u32, hold: bool) {
        mock::INFLIGHT.store(n, Ordering::Release);
        mock::HOLD.store(hold, Ordering::Release);
    }

    pub fn inflight() -> u32 {
        mock::INFLIGHT.load(Ordering::Acquire)
    }

    pub fn block(on: bool) {
        hw::MOCK_BLOCKED.store(on, Ordering::Release);
    }

    pub fn flushes() -> u32 {
        mock::FLUSHES.load(Ordering::Acquire)
    }

    /// The B10 TSC offset the slot held at the last flush.
    pub fn offset_at_flush() -> u64 {
        mock::OFFSET_AT_FLUSH.load(Ordering::Acquire)
    }

    pub fn vmcs(s: usize, v: usize, enc: u64) -> u64 {
        let mut out = 0;
        hw::Port.with(s, v, &mut |io| {
            out = io.read(enc).unwrap();
            true
        });
        out
    }

    pub fn set_vmcs(s: usize, v: usize, enc: u64, val: u64) {
        hw::Port.with(s, v, &mut |io| io.write(enc, val));
    }

    pub fn peek(s: usize, gpa: u64) -> u8 {
        // SAFETY: mock RAM frame.
        slot::with_slot(s, || unsafe { *(mock::translate(gpa).unwrap() as *const u8) })
    }

    pub fn poke(s: usize, gpa: u64, b: u8) {
        // SAFETY: mock RAM frame.
        slot::with_slot(s, || unsafe { *(mock::translate(gpa).unwrap() as *mut u8) = b });
    }
}

#[cfg(test)]
mod snap_test {
    use super::*;
    use crate::mgmt::guest_pause;

    fn paused(s: usize) {
        guest_pause::reset_on_start(s);
        snap_mock::boot(s, 2, true);
        guest_pause::complete_pause(s, 1000);
    }

    fn done(s: usize) {
        snap_mock::halt(s);
        guest_pause::reset_on_start(s);
    }

    #[test]
    fn vmcs_list_holds_no_host_state() {
        for (i, &f) in SNAP_VMCS_FIELDS.iter().enumerate() {
            assert!(!SNAP_VMCS_FIELDS[i + 1..].contains(&f), "duplicate {f:#x}");
            assert_ne!((f >> 10) & 3, 3, "host-state field {f:#x}");
            assert!(!matches!(
                f,
                vf::EPT_POINTER
                    | vf::IO_BITMAP_A
                    | vf::IO_BITMAP_B
                    | vf::MSR_BITMAP
                    | vf::VIRTUAL_APIC_PAGE_ADDR
                    | vf::APIC_ACCESS_ADDR
                    | vf::VMCS_LINK_POINTER
                    | vf::VIRTUAL_PROCESSOR_ID
            ));
        }
        for &f in vf::VMCS_CLONE_FIELDS {
            if (f >> 10) & 3 == 2 && f != vf::VMCS_LINK_POINTER {
                assert!(SNAP_VMCS_FIELDS.contains(&f), "missing guest field {f:#x}");
            }
        }
    }

    #[test]
    fn vmx_snapshot_round_trips_and_fits_the_envelope() {
        let s = 1;
        paused(s);
        snap_mock::set_vmcs(s, 1, vf::GUEST_RIP, 0xFFFF_FFFF_8100_0000);
        snap_mock::set_vmcs(s, 0, vf::VM_ENTRY_INTERRUPTION_INFO, 0x8000_0030);
        GUEST_MTRR_DEF.of(s).store(0xC06, Ordering::Release);
        guest_sched::snap_poke_for_test(s, 1, 77);
        LAST_HPET_TSC.of(s).store(9_000_000, Ordering::Release);
        let mut a = vec![0u8; 1024 * 1024];
        let n = snap_capture(s, &mut a).unwrap();
        // Worst case adds 16 KiB XSAVE per vCPU, two TSO frames, one ATAPI transfer.
        assert!(n + 4 * 16 * 1024 + 3 * 66 * 1024 < 768 * 1024, "{n}");
        snap_mock::set_vmcs(s, 1, vf::GUEST_RIP, 0x1000);
        snap_mock::set_vmcs(s, 0, vf::VM_ENTRY_INTERRUPTION_INFO, 0);
        GUEST_MTRR_DEF.of(s).store(0, Ordering::Release);
        guest_sched::snap_poke_for_test(s, 1, 0);
        LAST_HPET_TSC.of(s).store(400, Ordering::Release);
        assert_eq!(snap_check(s, &a[..n]), Some(true));
        assert_eq!(snap_mock::vmcs(s, 1, vf::GUEST_RIP), 0x1000, "check changes nothing");
        assert_eq!(LAST_HPET_TSC.of(s).load(Ordering::Acquire), 400);
        assert_eq!(snap_check(s, &a[..n - 1]), Some(false));
        assert_eq!(snap_apply(s, &a[..n], 500, 9), Some(true));
        assert_eq!(LAST_HPET_TSC.of(s).load(Ordering::Acquire), 0, "host pacing stamp restarts");
        assert_eq!(guest_pause::PAUSE_TSC.of(s).load(Ordering::Acquire), 500);
        assert_eq!(guest_pause::TSC_OFFSET_ACCUM.of(s).load(Ordering::Acquire), 9);
        let mut b = vec![0u8; n];
        assert_eq!(snap_capture(s, &mut b), Some(n));
        assert!(a[..n] == b[..]);
        GUEST_MTRR_DEF.of(s).store(0, Ordering::Release);
        guest_sched::snap_poke_for_test(s, 1, 0);
        done(s);
    }

    #[test]
    fn vmx_snapshot_refuses_unsafe_controls() {
        let s = 1;
        paused(s);
        let mut a = vec![0u8; 512 * 1024];
        let n = snap_capture(s, &mut a).unwrap();
        // vCPU 0 image follows 8+8+8+4 header bytes and one AP byte.
        let base = SNAP_REC_HEADER + 28 + 1;
        let at = |enc| base + field_ix(enc) * 8;
        for (enc, flip) in [
            (vf::SECONDARY_VM_EXEC_CONTROL, 0x02u64),
            (vf::PRIMARY_PROC_BASED_VM_EXEC_CONTROL, 1 << 31),
            (vf::VM_ENTRY_CONTROLS, 1 << 15),
            (vf::GUEST_CR4, GUEST_UEFI_CR4_VMXE),
            (vf::VM_ENTRY_INTERRUPTION_INFO, 0x8000_0480),
        ] {
            let mut bad = a[..n].to_vec();
            let i = at(enc);
            let v = u64::from_le_bytes(bad[i..i + 8].try_into().unwrap()) ^ flip;
            bad[i..i + 8].copy_from_slice(&v.to_le_bytes());
            assert_eq!(snap_check(s, &bad), Some(false), "{enc:#x}");
        }
        let mut ok = a[..n].to_vec();
        ok[at(vf::PRIMARY_PROC_BASED_VM_EXEC_CONTROL)] ^= WINDOW_BIT as u8;
        assert_eq!(snap_check(s, &ok), Some(true));
        done(s);
    }

    #[test]
    fn ram_copy_crosses_holes_and_the_4g_gap() {
        let s = 1;
        paused(s);
        let shape = snap_shape(s);
        assert_eq!(shape.gpa_of(mock::LOW), SNAP_HIGH_GPA);
        snap_mock::poke(s, mock::LOW - 4096, 0xA1);
        snap_mock::poke(s, SNAP_HIGH_GPA, 0xB2);
        let mut buf = vec![0xFFu8; SNAP_CHUNK];
        assert_eq!(snap_read_ram(s, &shape, mock::HOLE, &mut buf), Some(true));
        assert!(buf.iter().all(|&b| b == 0));
        assert_eq!(snap_read_ram(s, &shape, mock::LOW - 4096, &mut buf), Some(true));
        assert_eq!((buf[0], buf[4096]), (0xA1, 0xB2));
        snap_mock::poke(s, SNAP_HIGH_GPA, 0);
        assert_eq!(snap_write_ram(s, &shape, mock::LOW - 4096, &buf), Some(true));
        assert_eq!(snap_mock::peek(s, SNAP_HIGH_GPA), 0xB2);
        assert_eq!(snap_read_ram(s, &shape, shape.image_bytes(), &mut buf), Some(false));
        guest_pause::reset_on_start(s);
        assert_eq!(snap_read_ram(s, &shape, 0, &mut buf), None, "running slot is off limits");
        done(s);
    }
}
