# CLAUDE.md — RayNu-V Hypervisor
# Derived from RayNu-V Production Roadmap v1.2 (June 2026)
# This file governs ALL code generation, review, and architectural decisions.

## Identity

RayNu-V is a clean-slate Type-1 bare-metal hypervisor built from scratch in Rust,
optimized first for Dell PowerEdge R640 / R650 / R660 servers. It is the world's
first formally verified bare-metal hypervisor.

It does NOT compete on feature count. It competes on trust, simplicity, and provability.

---

## The Four Pillars

Every line of code, every design decision, every PR must advance at least one pillar.
If it doesn't serve a pillar, it doesn't ship.

| Tag  | Pillar                          | Priority            |
|------|---------------------------------|---------------------|
| [V]  | Formally Verified Core          | LONG-TERM NORTH STAR |
| [Z]  | Zero-Config Single Binary       | NEAR-TERM BET       |
| [D]  | Dell iDRAC-Native               | NEAR-TERM BET       |
| [A]  | Audit-First / FinOps-Native     | MEDIUM-TERM BET     |

### Pillar Priorities — How They Interact

- **[V] is the architectural north star.** It shapes HOW we write code today — minimal
  unsafe, explicit state machines, documented invariants, clean ownership — even when
  proofs are months away. We never write code that structurally prevents future verification.
- **[Z], [D], [A] are the near-to-medium term product bets.** They deliver demonstrable
  value early and form the commercial identity. They ship first.
- When pillars conflict, resolve in this order: safety ([V] architecture) > correctness
  ([A] audit trail) > simplicity ([Z] single binary) > hardware depth ([D] iDRAC).

---

## Repository Structure

```
boot/           — Early boot, firmware handoff, CPU bring-up
vmx/            — VT-x / VMX setup, VMCS management, entry/exit
memory/         — Physical allocators, page tables, EPT, address translation
devices/        — Emulated and passthrough device logic
sched/          — vCPU scheduling and runstate management
net/            — Virtual switch, packet filtering, SR-IOV
audit/          — Audit ring buffer, hash chain, report generation
mgmt/           — CLI, REST API, Web UI, VM lifecycle
migrate/        — VMware migration engine (vCenter, VMDK, OVF)
idrac/          — iDRAC Redfish client, hardware health integration
arch/           — x86 / R640-specific helpers
docs/           — Architecture decisions, subsystem notes
docs/adr/       — Architecture Decision Records (ADR-001 through ADR-013+)
tools/          — Build, debug, test, and verification scripts
```

---

## Proven Core Boundary

The Proven Core is the set of modules that receive formal Verus specifications and,
progressively, formal proofs. **Everything else** uses Rust's type system + testing only.

### INSIDE the Proven Core (~12,000 LOC budget: ~10,400 code + ~1,600 scaffolding)

| Module                    | LOC    | Why Inside (Criticality Reason)                                                |
|---------------------------|--------|--------------------------------------------------------------------------------|
| VMX lifecycle             | ~800   | Incorrect VMXON/VMXOFF = CPU in undefined VMX mode                             |
| VMCS management           | ~1,500 | Host-state corruption = guest owns the host (#1 escape vector)                 |
| EPT engine                | ~2,000 | THE memory isolation mechanism; single bug = silent host memory exposure        |
| Physical frame allocator  | ~1,500 | Double-alloc = two guests sharing a frame; UAF = guest accessing freed HV mem  |
| vCPU state management     | ~1,000 | Incomplete save/restore leaks host pointers to guest                           |
| Interrupt injection       | ~800   | Wrong injection = guest privilege escalation                                   |
| Hypercall interface       | ~500   | Only intentional guest→host channel; unvalidated = arbitrary host mem access   |
| MSR/CPUID/CR firewalls    | ~1,200 | Unfiltered MSR writes = guest subverts host security features                  |
| Audit log integrity       | ~600   | Tampered audit log = entire [A] pillar collapses                               |
| IPI confinement           | ~500   | Unconfined IPIs = cross-VM interference or host disruption                     |

**Hard limit: 15,000 LOC.** The ~3,000 LOC buffer is for proof scaffolding growth or
at most one small module promotion (requires ADR).

### OUTSIDE the Proven Core (do NOT formally verify)

- Device emulation (serial, RTC, virtio-blk, virtio-net, virtio-console)
- Virtual switch (L2 learning, VLAN, packet filtering)
- Management plane (CLI, REST API, Web UI, TOML config)
- VMware migration engine (vCenter reader, VMDK converter, config translator)
- Scheduler algorithms (credit-based, affinity, PLE)
- iDRAC integration (Redfish client, thermal, PERC, DIMM)
- Linux boot protocol (zero page, ACPI tables, kernel loader)
- Audit report generator (SOX/ISO templates, PDF/JSON/CSV)

### Scope Creep Rules

1. No module enters the Proven Core without a formal ADR justifying inclusion.
2. Default answer is always "outside."
3. Promotion requires LOC budget update + timeline impact assessment.
4. Demotion requires an ADR explaining why verification was abandoned.

---

## Formal Verification Maturity Model

Not all modules reach L3 at the same time. This is expected. The architecture is
always designed for L3 even when tooling isn't there yet.

| Level | Name                  | What It Means                                                        |
|-------|-----------------------|----------------------------------------------------------------------|
| L0    | Documented Invariants | Invariants in code comments + doc comments only                      |
| L1    | Runtime-Enforced      | assert!() / debug_assert!() at entry/exit. Kani for unsafe blocks.   |
| L2    | Spec-Written          | Verus .spec.rs files with ghost state, pre/post conditions.          |
| L3    | Proof-Complete        | cargo verus --verify passes. Spec satisfied for all inputs.          |

**Key rule:** L1 with extensive fuzz testing is far safer than unverified code.
Runtime assertions are KEPT even at L3 (defense-in-depth).

**Fallback chain:** Verus → Kani → runtime assertions + fuzzing. Never blocked.

### EPT Isolation Theorem — The Headline Proof

**ADR-004 formal statement:**
> For every valid EPT mapping from a guest-physical address to a host-physical frame,
> that frame is exclusively owned by the mapping guest and belongs to neither the
> hypervisor nor any other guest.

"Exclusively owned" = exactly one guest maps that frame at any point in time.
"Belongs to neither" = frame not in HV page tables and not in any other guest's EPT.
Must hold across: map, unmap, EPT violation handling, and live migration page transfer.

**Proof progression:**
- M2: Spec written (L2). Runtime assertions enforce. Kani bounded checks.
- M3: Proof attempted for 4K-page, single guest. Gaps documented.
- M4: Extended to N guests. Large page added to spec (may stay L2).
- M5: Large page proof attempted. NUMA added to spec.
- M6: Full proof including live migration. External spec review.

---

## File Conventions

### Proven Core Modules — Four-File Convention

```
module/
├── module.rs           # Executable Rust code
├── module_spec.rs      # Verus specifications (ghost state, pre/post conditions)
├── module_proof.rs     # Verus proofs (may be partial — gaps documented with TODO)
└── module_test.rs      # Kani bounded checks + fuzz targets + unit/integration tests
```

### All Other Modules — Standard Convention

```
module/
├── module.rs           # Executable Rust code
└── module_test.rs      # Unit tests + integration tests + fuzz targets
```

---

## Coding Standards

### Language & Safety

- **Language:** Rust (edition 2021). C only if Rust proves too slow for early boot stubs.
- **unsafe blocks:** Kept absolutely minimal. Every unsafe block MUST have:
  - `// SAFETY:` comment explaining why it's sound
  - `// KANI-TARGET` tag for future bounded verification
  - A corresponding entry in the module's _test.rs for Kani checking
- **No hidden global state.** All mutable globals require a spinlock + justification comment.
- **Explicit state machines.** Use enum-based states, not boolean flags.
- **Clean ownership.** Every allocation has a documented owner. Every reference has a clear lifetime.
- **Defensive code.** Early assertions, explicit error paths. Panic > silent corruption.
- **No third-party firmware state mutation [ADR-016].** Never force or rewrite a
  guest/foreign firmware's internal control state (stack frames, forced returns,
  advancing RIP past a check, poking a gState, injecting a fault to steer flow)
  to manufacture forward progress. We do not own its invariants; forcing one
  violates the next. Drive guests only through **architected inputs**: interrupts,
  device register/DMA responses, memory the spec says is ours, and documented ABI
  returns. Tell for this smell in review/history: a fix described as "force X to
  return / skip its check / poke its state / inject a fault to unstick it" — that
  is a self-inflicted wound (see ADR-016, the `3k–3o` OVMF WaitForEvent chain).
  If you own the firmware (RayNu-F), you signal the wait; you do not corrupt one.

### Invariant Documentation

Every function in the Proven Core MUST document its invariants:

```rust
/// Allocate a single physical frame.
///
/// INVARIANTS:
///   - Returned frame was NOT previously allocated
///   - After return, frame IS in the allocated set
///   - No other frame's allocation status changed
///
/// VERIFICATION: L2 (spec written) — see frame_allocator_spec.rs
/// FALLBACK: L1 (runtime assert at entry + exit)
pub fn allocate_frame(&mut self) -> Option<PhysFrame> {
    // ...
}
```

### Comments & Documentation

- All low-level hardware interactions get detailed comments citing the relevant
  Intel SDM / Dell iDRAC / PCIe spec section.
- Every VM exit reason handler documents: what triggered it, what we emulate, what we inject.
- Design decisions reference the relevant ADR (e.g., "Per ADR-004, this mapping must satisfy...").

### Audit Logging

Every security-relevant action MUST emit an audit event:

```rust
audit_log!(AuditEvent::VmcsCreated { timestamp, vcpu_id, vmcs_phys_addr });
audit_log!(AuditEvent::EptMapped { timestamp, guest_id, gpa, hpa, permissions });
audit_log!(AuditEvent::MsrBlocked { timestamp, vcpu_id, msr_index, access_type });
```

Categories of mandatory audit events:
- VMX lifecycle (enable, disable, launch, exit, resume)
- Memory operations (frame alloc/free, EPT map/unmap, EPT violation)
- VM lifecycle (create, start, stop, delete, snapshot, migrate)
- Admin actions (login, config change, quota change)
- Hardware events (thermal alert, PSU change, DIMM error)
- Security events (blocked MSR, blocked I/O port, #GP injection)

---

## Single-Binary Architecture [Z]

Everything compiles to one `r640-hypervisor.efi`. No OS, no packages, no config files.

### Binary Layout (PE/COFF sections)

```
.text / .rodata / .data / .bss  — Compiled Rust (HV core + all code)
.assets.kernel                   — zstd-compressed Linux kernel (~8 MB)
.assets.initrd                   — zstd-compressed initrd (~4 MB)
.assets.webui                    — zstd-compressed Web UI SPA (~1 MB)
.assets.schemas                  — zstd-compressed audit schemas (~100 KB)
.assets.vmconfigs                — Default VM config templates (TOML)
```

### Size Budget

- **Target:** 15 MB total
- **Hard limit:** 20 MB (triggers size audit if exceeded)
- **Rule:** Non-critical assets (Web UI, migration engine, report templates) are
  lazy-decompressed at first use. They do NOT affect boot time.
- **Fallback:** Split-mode deployment (.efi core + /assets/ on ESP) for constrained envs.

---

## Dell R640 Hardware Focus [D]

### Tier 1 — Low Risk (Self-Sufficient)

- COM1 serial via iDRAC virtual console
- Redfish API: thermal, fan, PSU status
- SMBIOS: DIMM topology, NUMA layout
- ACPI MADT: socket/core topology
- ACPI SRAT/SLIT: NUMA distance tables
- Intel X710 NIC awareness (onboard)
- NVMe direct passthrough

### Tier 2 — High Risk (Requires Dell Partnership or Reverse-Engineering)

- PERC H740P RAID health via Dell-specific Redfish extensions
- DIMM SPD detailed data beyond standard SMBIOS
- Predictive failure alerts (Dell-specific OEM Redfish schemas)
- Auto-throttle VMs on hardware degradation signals

**Rule:** Never block a milestone on Tier 2. Tier 1 is always sufficient to ship.

---

## Architecture Decision Records (ADRs)

All ADRs live in `docs/adr/`. Format: numbered, dated, context/decision/rationale/consequences.

| ADR   | Title                                  | Key Decision                                                   |
|-------|----------------------------------------|----------------------------------------------------------------|
| 001   | Why Verus + Kani                       | Dual-tool: Verus for correctness, Kani for unsafe blocks       |
| 002   | Proven Core Boundary                   | Only security-critical modules verified; scope changes need ADR |
| 003   | Single-Binary Asset Strategy           | PE/COFF sections + zstd + lazy load; 15 MB target, 20 MB limit |
| 004   | EPT Isolation Theorem Definition       | Tightened: "exclusively owned... belongs to neither"           |
| 005   | iDRAC Integration Tiers                | Tier 1 (low-risk, self-sufficient) vs Tier 2 (Dell partnership) |
| 006   | Verification Maturity Model            | L0→L1→L2→L3; ship at L1/L2 if tooling blocks L3               |
| 007   | VMware Migration as Dedicated Workstream | Own milestone (M5.5); outside Proven Core                     |
| 008   | Proof Maintenance & Toolchain Pinning  | Pin versions; nightly regression; ~1 week/quarter maintenance  |
| 009   | Mount Everest Product Loop (M7)        | Single-host ship: iDRAC boot + network UI + ISO; R640 hard gate; cluster was M8 — **M8 = operator hardening / M9 = cluster (ADR-018)** |
| 010   | Living Verification Paper              | Progressive public audit artifact; evidence-only sections (ADR-010)          |
| 011   | Evidence Mode ESP Flag                 | `paperverbose.txt` triggers L1 evidence bundle on serial                     |
| 012   | UEFI NIC HTTP Listen (E3)              | In-binary Tcp4/SNP HTTP PRE-EBS; M7.6; post-EBS SNP rejected 2026-08-17 |
| 013   | Management Network Architecture        | Native NIC + smoltcp for lifetime HTTP (E3b); SPA stays on BCM5720 `:38`. Appendix C (2026-10-13): **M8.9** admin-attached guest NIC, egress `:39`, not M8.8.5. **M8.9 closed on iron `0d865c7f` (2026-10-27):** guest LAN on `:39`, SPA-saved address delivered as an SMBIOS Type 11 systemd credential, SSH from another machine (ADR-021 D3/D7/D8 lived; wave 1 closed). Management reply buffer **64 KiB** |
| 014   | Multi-guest-OS image and install path  | Typed ISO (`linux_iso`/`windows_iso`/`generic_uefi`); UEFI+virtio product boot; bzImage = lab G0 only |
| 015   | Stage 46 close path is PR #229         | Park PR #231; Stage 46 closes on #229 only; COMMAND/CF8/ROM/hide-slot0/retaddr/ConIn/callsite/WFE-return closed; 9474ab6 state4 poke dest=0x7ff18340 then #PF cr2=0xffffffffffffffb8 rip=0x7ff0e018 still ataio=0; firmware WFE event #PF; do not claim ISO-INSTALL-OK |
| 016   | RayNu-F — be the guest firmware for E5 | Be the guest UEFI boot env ourselves (own EFI system table + boot services over virtio-blk/CD) instead of puppeting OVMF; RayNu-F is a subsystem in the single binary, outside Proven Core; disable the 3k–3o OVMF forcing (self-inflicted the 9474ab6/4e16b59 NULL-event #PF + CpuDeadLoop); **No third-party firmware state mutation**; do not claim ISO-INSTALL-OK |
| 017   | Guest reset under RayNu-F (F7)        | Disk-before-ISO; `reset_keep_disk`; CF9/KBC/TF; cap=1; HANDLE_DISK Vendor path; nested `fe4785a` reboot-to-disk (`DISK-BOOT-OK` + `root=UUID=`); do not claim ISO-INSTALL-OK |
| 018   | Post-Everest M8 operator hardening    | Everest CLOSED on iron `f72b4276`; rollback kit `v0.1.0-everest-closed`; M8 = persist/TLS/auth/console/upload/catalog/Windows-later; cluster → **M9**; no Proven Core expansion |
| 019   | Guests screen is the spare boot policy | Guests lists the latched spare image and chooses boot or `linux_iso`. Slice 1 places only the 8 GiB window. Windows is refused. Decision 9 reserves an ISO library at the high end of RAYNU-SPARE. M8.8 lived on `c3a70e62`. Rollback `v0.1.0-m8-8-ubuntu` |
| 020   | RayNu VM Generation 1                  | One specified VM that boots unmodified OS media. RayNu-F stays host-side and outside the Proven Core. Phases 0–5. Patched Alpine reboot-to-disk lived; the patcher is still on the product path. Not built past that. |
| 021   | Professional-grade bar: Shipment 1 and the final SKU | One catalog (A–K; lived / in flight / planned) is the single source for `site/sku.json` via `./tools/sync-sku-site.sh`; S1 = dedicated-box letter; **build order = waves 0–17 + V**, one iron thread per wave; `./tools/sync-sku-site.sh --next` says what to pick up (`.cursor/rules/build-order.mdc`); no Proven Core expansion |
| 022   | One guest model, N guest slots         | A second product guest is a second instance of the one guest machine, not a second implementation. Per-guest state banks (`guest/slot.rs`, `MAX_GUESTS = 4`); a slot is a whole machine built from leftover DRAM; one launch path and one exit path; `vmx/guest_sched.rs` time-slices the slots (2 ms quantum) and carries the CPU state the VMCS does not hold; disk span, console and uplink are per slot. Keeps any-Linux and Windows open. **Lived on iron `4f581a4dcd93` (2026-11-17):** two product guests side by side (ADR-021 B6); no Proven Core expansion |
| 023   | N virtual CPUs per guest slot, time-sliced on one host core | One VMCS per vCPU; the scheduler unit is (slot, vcpu); APs start by INIT/SIPI; xAPIC only. N CPUs visible, one core of capacity. Lived on iron `505ef6bdbc73` / run `44336344309` (2026-11-18): Ubuntu `nproc` printed `2`. Host multi-core is B21 (ADR-024). Outside the Proven Core except `GuestCpuSaved` |
| 024   | Guest vCPUs on host cores: one monitor lock, a run queue per core | Guests run in parallel; hypervisor work runs one core at a time. One thread per physical core. Core 0 stays the home core. Cap is `min(4, cores online)` once more than one core is online. Lived on iron `caf9ad37a9c4` / run `47529115220` (2026-12-05): Ubuntu `nproc` printed `2` with the second vCPU on its own host core. B22 (Final, wave 11) splits the lock. Wave 7 stays open |
| 025   | Guest clock: one TSC base for every timer, no drift at idle | Lived on iron `bd75a134e47e` / run `47567935913`. After Linux handoff the ACPI PM timer, HPET, PIT channel 0, CMOS RTC, and the virtual local-APIC timer are functions of one host TSC (host ACPI PM timer, else 100 ms Stall, else CPUID `0x15`, else `0x16`). A D10 reply older than 2 seconds is discarded. Periodic deadlines advance by exact multiples of the period (`u128`). kvmclock and leaf `0x4000_0000` stay Wave 17 K3. Wave 7 stays open. Not a tag. No Proven Core expansion |
| 026   | RayNu-F 2.0 — Enterprise Guest Firmware and Windows Guests (B13) | One guest firmware for every OS. Windows Server boots from unmodified media onto a virtual NVMe disk the inbox driver already has (`stornvme.sys`). DiskIo, SimpleFileSystem, per-guest NVRAM, and the generic boot manager land in `raynu_f/`. Outside the Proven Core. B13 stays planned on Wave 12 (ADR-021). ADR-026's own text still says Wave 11; that ADR was written before Wave 10 was inserted. No code in this ADR |
| 027   | Wave 10 foundations after Shipment 1 | Proposed plan for B23 (split `vmx/guest_uefi.rs`), then B22 (replace the `arch/host_smp.rs` monitor lock), then honest I2/I3/I4. Catalog rows stay `planned`. H3 lived 2026-12-13. S1 is 68 of 68. Wave 10 is current. No code in this ADR |

**Rule:** Any new ADR is added here AND to `docs/adr/ADR-NNN.md`.

---

## Verification Toolchain

### Tools

- **Verus** (Microsoft Research) — SMT-based formal verification for Rust. Primary tool.
- **Kani** (Amazon) — Bounded model checking for unsafe Rust. Secondary tool.
- **AFL / libfuzzer** — Fuzz testing for Proven Core modules.

### CI Pipeline

```
cargo build --release --target x86_64-unknown-uefi    # Must produce one .efi
cargo test                                              # Unit + integration tests
cargo kani                                              # Bounded checks for unsafe
cargo verus --verify                                    # Formal proofs (Proven Core)
```

### Toolchain Pinning (ADR-008)

- Verus version and Rust nightly are pinned in `rust-toolchain.toml` and `verus-version.toml`.
- Proofs re-verified on every commit against pinned versions.
- Nightly CI job runs proofs against latest Verus to detect upcoming breakage.
- Toolchain upgrades are discrete engineering tasks with their own time budget.
- Budget ~1 week/quarter for proof maintenance after initial L3 delivery.

---

## Implementation Priorities (Milestone Order)

| #    | Milestone                       | Weeks  | Key Gate                                              |
|------|---------------------------------|--------|-------------------------------------------------------|
| M0   | It Boots                        | 1–3    | Boots on R640, serial works, Verus CI passes           |
| M1   | VMX Works                       | 4–10   | VMLAUNCH/VMEXIT, VMCS specs (L2), first L3 proofs     |
| M2   | Guest Executes Real Code        | 11–24  | EPT spec (L2), allocator proof (L3), guest runs code   |
| M3   | Linux Boots                     | 25–35  | Unmodified Linux 6.x to shell, verification checkpoint |
| M4   | Usable VM Platform              | 36–51  | 4+ VMs, SMP, storage, network, EPT L3 for N guests    |
| M5   | Operationally Viable            | 52–67  | Full mgmt plane, audit engine, SOX/ISO reports         |
| M5.5 | VMware Migration Workstream     | 60–70  | 10+ VMs migrated from vCenter in one command           |
| M6   | Production Ready                | 68–100 | HA, security hardened, 72-hr soak, external audit      |
| M7   | Mount Everest (single-host ship)| 101–   | iDRAC boot on real R640 + network UI + Linux ISO install (**CLOSED on iron 2026-09-11**, ADR-018) |
| M8   | Operator product hardening      | after M7 | Persist → TLS → auth → console → ISO upload → catalog → Windows. **M8.7** PERC Fusion mailbox on RAYNU-SPARE. **M8.8** Ubuntu ISO library on the spare (M8.8.1–M8.8.4, ADR-019 decision 9, packed, not lived). No doorbell (ADR-018) |
| M9   | Cluster / elasticity (sketch)   | after M8 | vMotion-like, DRS-like placement, hot-add (not M7/M8 blockers) |

**M0 note (lived):** Boot gates through M6 closed on **Latitude + QEMU**. The original “boots on R640” claim is the hard **M7.5** iron gate (`RAYNU-V-R640-BOOT-OK`) — see ADR-009.

### Current progress (lived, not aspirational)

**Lab disks (2026-09-26):** Ubuntu 26.04 is the standing OS on PERC VD **UBUNTU0** (~400 GB). **RAYNU-SPARE** (~2.9 TB) is empty. Do not format either. Do not open the H840. Map: [`docs/runbooks/r640_perc_lab.md`](docs/runbooks/r640_perc_lab.md). **M8.7 fusion status** lived on `22ce3728`: scratch pad 0 `0xb73c0fed` READY, `mapped=1`, H840 not mapped, xscale `outbound_msg_0` was 0. The next EFI posts one IOC init and one LD list and does not store the doorbell. A5 is parked. perc stays 15 until a lived READ.

**M6 closed** (EXT → `RAYNU-V-M6-EXT-OK`; `80 verified, 0 errors`). Production-ready bar met on Latitude/QEMU.  
**Mount Everest (M7) CLOSED on iron** (2026-09-11, EFI `f72b4276` / `--run 34552377351`): coexist `HOST-NIC-HTTP-OK` on `10.99.99.145:8443` → SPA Start of RayNu-F ISO → `RAYNU-V-M7-ISO-INSTALL-OK` → `RAYNU-V-RAYNU-F-DISK-BOOT-OK` → second Linux `root=UUID=` → `login:`. Through M7.4 closed on Latitude; M7.5–M7.8 + E4 + E5 Phase A (`56a3ffd`) + Phase B on iron. **Next is M8** operator hardening ([ADR-018](docs/adr/ADR-018.md), [docs/m8_plan.md](docs/m8_plan.md)) — leftover-disk persist across HV reboot, then TLS/auth/console. Cluster is **M9**. HDA overall stays 99% (not 100%). **What to build next:** `./tools/sync-sku-site.sh --next` (ADR-021 waves; rule `.cursor/rules/build-order.mdc`). **Iron rollback for M8.0:** GitHub Latest [`v0.1.0-everest-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.0-everest-closed) → git `f72b4276d198b5e90147e9be1037d0d0b7213a28` / CI `--run 34552377351` / EFI SHA256 `e74460ff0e248a06d2e4ab546684d1006edd25855f50c8dc27dc202facab9cbc` (COM2 `build: sha=f72b4276d198`). Do not flash a later persist prototype as the known-good. Do not F11 `34548550755` / `7f8dc0a9`. Plan: [docs/m7_plan.md](docs/m7_plan.md) (closed). HDA: [docs/hda.md](docs/hda.md). Lived: [docs/progress.md](docs/progress.md). Rule: [`.cursor/rules/iron-rollback.mdc`](.cursor/rules/iron-rollback.mdc). **M8 / persist / LOI work: read [docs/m8_state.md](docs/m8_state.md) first** (known-good builds, prototype table, diagnosis, Phase 0–3 plan).

### What next (run this, do not guess)

When the user asks **"what next"**, **"what should we build next"**, **"what do I pick up"**,
**"next gate"**, or you must decide the next task yourself:

```bash
./tools/sync-sku-site.sh --next
```

It prints the current ADR-021 wave, the rows to pick up in order with the one
**iron thread** marked, and host-first filler for when the R640 is busy. Answer
from its output, start with the first row it prints unless the user names
another, and quote it in the reply. The order behind it is the **Build order**
section of [ADR-021](docs/adr/ADR-021.md); the procedure when a gate passes is
[`.cursor/rules/build-order.mdc`](.cursor/rules/build-order.mdc) (set the row
`lived` with evidence, run `./tools/sync-sku-site.sh`, stage `site/sku.json`,
run `--next` again). Do not pick a row from a later wave for iron work, and do
not derive a percent-to-GA from the catalog counts (HDA stays 99%).

### Risk Hotspots

- **M2 is the #1 risk.** EPT + interrupt virtualization is where hypervisors stall. Plan 14–18 weeks.
- **M3 is the #2 risk.** Real kernels expose every emulation gap. Plan 11–14 weeks.
- **EPT proof is the #1 verification risk.** Spec in M2, partial proof in M4, full proof in M6.
- **M7 iron risk:** Latitude/QEMU ≠ R640. Do not close M7 without real PowerEdge evidence.
- **M7 product risk:** in-process REST ≠ network UI; bzImage/initrd ≠ arbitrary ISO install (ADR-014: product path is UEFI+virtio, typed ISO).

---

## When Making Changes

### Pre-Change Checklist

1. **Identify pillar(s).** Which of [V], [Z], [D], [A] does this change serve?
   If none, reconsider whether the change belongs in RayNu-V.
2. **Identify subsystem(s).** Which directory/module is affected?
3. **Check the Proven Core boundary.** Is the affected module inside or outside?
   - Inside: four-file convention applies. Update spec + proof + test.
   - Outside: standard Rust + tests.
4. **Check relevant ADR.** Does an existing ADR govern this area? Follow it.
5. **Check verification maturity.** What level is this module at (L0/L1/L2/L3)?
   - Your change must not regress the maturity level.
   - If adding new functionality to a Proven Core module, add corresponding
     invariant documentation (L0), runtime assertions (L1), and spec updates (L2).
6. **Check audit impact.** Does this change introduce a security-relevant action?
   If yes, add an audit_log!() call.
7. **Check binary size.** If adding an embedded asset, update the size budget.

### Post-Change Checklist

1. All existing tests pass.
2. `cargo verus --verify` still passes (if Proven Core module changed).
3. `cargo kani` still passes (if unsafe blocks changed).
4. No new unsafe blocks without `// SAFETY:` + `// KANI-TARGET`.
5. No new global mutable state without spinlock + justification.
6. Documentation updated if architecture changed.
7. ADR written if a new architectural decision was made.
8. Bootability preserved on R640 (or QEMU+OVMF for CI).

---

## Testing Strategy

### Per-Module (Continuous)

- Unit tests for all public functions
- Kani bounded checks for all unsafe blocks in Proven Core
- Fuzz targets for all Proven Core modules that process variable-length input

### Per-Milestone (Gate)

- Integration test: boot-to-halt (M0), VMLAUNCH/VMEXIT cycle (M1),
  guest code execution through M2.5 (`./tools/qemu-boot-test.sh`),
  L2 host gate M2.6 (`cargo test` → `RAYNU-V-M2-L2-OK`),
  L3-attempt host gate M3.14 (`cargo test` → `RAYNU-V-M3-L3-OK`),
  frozen Verus pin M3.15 (`./tools/verus-smoke.sh` → `RAYNU-V-M3-VERUS-OK`),
  Verus L3-link M3.16 (`./tools/verus-link-smoke.sh` → `RAYNU-V-M3-L3-LINK-OK`),
  true L3 verify M3.17 (`./tools/verus-verify-smoke.sh` → `RAYNU-V-M3-L3-VERIFY-OK`),
  L3 refine M3.18 (`./tools/verus-refine-smoke.sh` → `RAYNU-V-M3-L3-REFINE-OK`),
  Linux shell (M3), multi-VM (M4)
- Verification checkpoint: which modules are at L0/L1/L2/L3
  (see [docs/progress.md](docs/progress.md))
- Audit trail validation: all expected events present and correctly sequenced
- Binary size check: within 15 MB target

### Pre-Production (M6) — closed on Latitude/QEMU

- 72-hour soak test (memory leaks, scheduler fairness, exit rate stability)
- Fault injection (kill vCPUs, corrupt pages, drop IRQs, network partition)
- External security audit (auditor runs `verus --verify`)
- External spec review (independent: "are we proving the right things?")
- Proof maintenance dry run (upgrade Verus, re-verify, measure breakage)
- R640 hardware CI (real iron, not just QEMU) — **deferred into M7 iron track** (ADR-009)

### Mount Everest (M7) — shippable single-host

- EFI release kit (checksums, size gate, USB/iDRAC vMedia runbook)
- Real R640 boot via iDRAC virtual media / USB (`RAYNU-V-R640-BOOT-OK`)
- Network-reachable TLS/HTTP Web UI + REST
- Datastore + Linux ISO install path (CD-ROM or extract-boot MVP)
- Create-VM / media attach in the Web UI
- Cluster features (vMotion-like, DRS-like, hot-add) → **M9**, not M7/M8 ([ADR-018](docs/adr/ADR-018.md))
- Operator polish (persist / TLS / auth / console / ISO upload / catalog) → **M8**, not a reopened Everest
- **Iron rollback for the standing SPA:** [`v0.1.0-m8-a4s`](https://github.com/vikkp/RayNu/releases/tag/v0.1.0-m8-a4s) (`1f33eeda` / `--run 36137732145` / EFI SHA256 `5539d83806e120eb6c331c11281407c0f902b121a770c7faa46d6a1a26280693`). Not GitHub Latest.
- **Iron rollback for the Everest loop:** GitHub Latest [`v0.1.0-everest-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.0-everest-closed) (`f72b4276` / `--run 34552377351` / EFI SHA256 `e74460ff0e248a06d2e4ab546684d1006edd25855f50c8dc27dc202facab9cbc`)

---

## Build & Run

### Build

```bash
# Install nightly Rust + UEFI target
rustup toolchain install nightly
rustup default nightly
rustup component add rust-src

# Build the single .efi binary
cargo build --release --target x86_64-unknown-uefi

# Output: target/x86_64-unknown-uefi/release/r640-hypervisor.efi
```

### Test in QEMU (before touching real R640)

```bash
mkdir -p esp/EFI/BOOT
cp target/x86_64-unknown-uefi/release/r640-hypervisor.efi esp/EFI/BOOT/BOOTX64.EFI
qemu-system-x86_64 \
    -bios /usr/share/OVMF/OVMF_CODE.fd \
    -drive format=raw,file=fat:rw:esp \
    -serial stdio \
    -m 512M \
    -enable-kvm \
    -cpu host
```

### Deploy to R640

**M8.9 close rollback (current, for a wave 2 flash):** [`v0.1.0-m8-9-lan`](https://github.com/vikkp/RayNu/releases/tag/v0.1.0-m8-9-lan)
→ EFI `0d865c7fcb0a53ef95039463c8d40ff1c7707db5` / CI `--run 40603110937` /
SHA256 `df6fc3465cecf1eaf058d5c8e675501827c16eb55e7b2c9758bc5e68326ad91b`.
COM2 must read `build: sha=0d865c7fcb0a`. Not GitHub Latest.
**M8.8 close rollback (older, guest without a LAN):** [`v0.1.0-m8-8-ubuntu`](https://github.com/vikkp/RayNu/releases/tag/v0.1.0-m8-8-ubuntu)
→ EFI `c3a70e623aec376e548d2553932ce3fe54026468` / CI `--run 38454398693` /
SHA256 `08ef31ba87136577102ac378d8e0a512327994e8794c41c64444f5be5f8812c4`.
COM2 must read `build: sha=c3a70e623aec`. Not GitHub Latest.
**Standing-SPA rollback:** [`v0.1.0-m8-a4s`](https://github.com/vikkp/RayNu/releases/tag/v0.1.0-m8-a4s)
→ EFI built from `1f33eeda72f99e432204dc943386d99d3d341be8` / CI `--run 36137732145` /
SHA256 `5539d83806e120eb6c331c11281407c0f902b121a770c7faa46d6a1a26280693`.
COM2 must read `build: sha=1f33eeda72f9`. Not GitHub Latest.
**Current rollback (GitHub Latest):** [`v0.1.8-wave8-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.8-wave8-closed) → Wave 8 closed. Iron source `5c3b0cb80170e34db4d4d83da30498daded2e46c` / CI `--run 47646315215` (`build: sha=3eb66d164c5e run=47646315215`). CI artifact SHA256 `dbcd3459eee00576321417e41470602f74fbcc4966beeeaf2a6ca66c8b7281bd`. A rebuild of the tag does not stamp `3eb66d164c5e`. Wave 9 is closed on `ef68e1c6094e` / `--run 48376799739` (CI artifact SHA256 `4f90eb39b6d446a0f7d0b063a92352f41637718b08cfa76ba133e07b6229eabd`). S1 is 68 of 68 lived. Wave 10 is current. Planned tag `v0.1.9-wave9-closed` is not pushed. A rebuild of that tag commit does not stamp `ef68e1c6094e`. Previous [`v0.1.7-wave7-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.7-wave7-closed) (`4a5e0013e7ee` / `--run 47597904659`, CI artifact SHA256 `a813ec1e175e15625f40176b53bc3d459325ec34ec5b721d48a014a9e7678646`). Older [`v0.1.7-b6`](https://github.com/vikkp/RayNu/releases/tag/v0.1.7-b6) (`4f581a4dcd93` / `--run 44174137515`).
**Everest-loop rollback (M7 pin, not Latest):**
[`v0.1.0-everest-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.0-everest-closed)
→ git `f72b4276d198b5e90147e9be1037d0d0b7213a28` / CI `--run 34552377351` /
EFI SHA256 `e74460ff0e248a06d2e4ab546684d1006edd25855f50c8dc27dc202facab9cbc`.
COM2 must read `build: sha=f72b4276d198`. Do not F11 `34548550755` / `7f8dc0a9`. Checkpoint, not 1.0/GA.
In-tree kit `releases/v0.1.0-everest-closed/` is PR #243 (open). See
[`.cursor/rules/iron-rollback.mdc`](.cursor/rules/iron-rollback.mdc).

```bash
# Preferred: download the Latest release EFI (verify SHA256 above), then
# copy .efi to USB stick formatted as FAT32 EFI System Partition
# Or: upload via iDRAC virtual media
# Boot from USB / virtual media
# RayNu-V boots. VMs run. That's it.
```

---

## What This Project Is NOT

- NOT a Linux distribution with KVM bolted on.
- NOT a port of Xen, bhyve, or any existing hypervisor.
- NOT a general-purpose OS. RayNu-V has no userspace, no shell, no package manager.
- NOT a research prototype. This is production-targeted from M0.
- NOT feature-competitive with ESXi on day one. We ship fewer features, but every
  feature we ship is auditable, metered, and (for the Proven Core) mathematically verified.

---

## Risk Awareness

| ID   | Risk                                           | Severity    | Key Mitigation                                      |
|------|-------------------------------------------------|-------------|------------------------------------------------------|
| R01  | EPT bugs → silent memory corruption             | HIGH        | Spec L2 in M2, proof L3 by M4, fuzz testing         |
| R05  | Live migration exposes guest memory              | HIGH        | Verus proof target; runtime assertions; memory zero  |
| R09  | Specs are wrong (prove the wrong thing)          | HIGH        | External spec review + fuzz Proven Core              |
| R10  | Single developer velocity                        | HIGH        | Near-term bets ship value early; V is north star     |
| R08  | Proof effort exceeds estimates                   | MEDIUM-HIGH | AI-assisted proofs; maturity model allows L1/L2 ship |
| R14  | Proof maintenance burden post-delivery           | MEDIUM      | Pin toolchain; nightly regression; ~1 wk/quarter     |

Full risk register: see `docs/risk_register.md` (14 risks total).

---

## Identity Statement

> **RayNu-V** — A commercially targeted, single-binary Type-1 hypervisor
> designed for formal verification from day one.
>
> One binary. Dell PowerEdge first (hardware we own and test on).
> Built toward VMware import, SOX-ready audit trails, and a machine-checked
> Proven Core — not just test results.
>
> North star: Memory isolation isn't tested. It's proved.
> (Roadmap tense — proofs are earned incrementally; see ADR-006.)
