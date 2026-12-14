# 2026-12-14 — `b782dca9` B23 lived (live Proven Core on the guest path)

**B23 lived** on the R640 under UEFI Secure Boot. Wave 10 stays open. `B22`, `I2`, `I3`, and `I4` stay planned. S1 stays 68 of 68. HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

## Provenance

| Field | Value |
|-------|-------|
| Date (CT) | Monday 14 December 2026, America/Chicago |
| Host | Dell PowerEdge R640, service tag D0324Y2 |
| EFI stamp | `build: sha=b782dca9a1bd run=49352561672` |
| Source commit | `b782dca9a1bdfe0b92e7eaff2b7b461c56f5dd22` |
| Merge | PR #461 merged as `732e6800a2ec6844d8f4261b21b7d9a80379e490`. `b782dca9` stays in that history |
| CI | push run [`49352561672`](https://github.com/vikkp/RayNu/actions/runs/49352561672), 103 checks success. UEFI release job `151877546630` |
| Unsigned SHA-256 | `960eabca76229d6de960d44d54467eafb5f045977a9ac6b3c8e323c5b01805a6` |
| Signed stick SHA-256 | `80b39fb0e4fac632e935289fe6ec09abaed017a8efb0a995da61a215e79265c4` |
| Proven Core | 4,406 / 15,000 lines (10 ADR-002 modules + their `*_spec.rs`) |
| Guests | Ubuntu 26.04 at `10.99.99.200` (2 vCPUs) and Alpine 3.21 at `10.99.99.203` (1 vCPU) |

A rebuild of `b782dca9` does not stamp `b782dca9a1bd` unless `GITHUB_SHA` and `GITHUB_RUN_ID` are those values.

## Gate 1 — two guests

Ubuntu 26.04 (`.200`, 2 vCPUs) and Alpine 3.21 (`.203`, 1 vCPU) both reached `login:` and answered SSH. COM2 showed `guests on=2` and `boot: B21 cores 0:[1.0] 1:[0.1] 2:[0.0]`.

## Gate 2 — six live Proven Core markers

COM2 printed `boot: B23 vmcs launched` and `boot: B23 vcpu running` for `(0,0)`, `(0,1)`, and `(1,0)`. There was no `launch refused` line and no `HPA span overlap` line.

## Gate 3 — live `VMCALL`

From Alpine (`.203`): `nop(0) = 0x0` and `bad(99) = 0xffffffffffffffff` (`UnknownNr`). Alpine and Ubuntu both stayed up.

`note_vmcall_err()` in `vmx/guest_uefi/home.rs` used `serial::write_str`, `write_dec`, and `write_line`. Those writers are hushed while Linux `earlycon_share` is on, so the `boot: B23 vmcall` line did not echo on COM2 during that probe. The guest registers are the evidence for this gate. Switching that line to the `_nowait` writers is deferred to B22. It is not part of this lived close.

## Gate 4 — Alpine Stop then Start

Alpine was stopped and started again while Ubuntu stayed up (`up 7 min`; Alpine `up 0 min` after the restart). COM2 did not print `B23 vmcs rebind failed` or `B23 hpa span re-register overlap`.
