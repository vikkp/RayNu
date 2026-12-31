# 2026-12-31 — Wave 12 B16 and Wave 13 C13 lived (guest disk and memory snapshots; revert)

STATUS=closed

**B16 lived. C13 lived. Wave 12 closed 2026-12-31 (9 of 9 lived: `B10`–`B18`).** Offline disk snapshots, live disk + RAM snapshots, and atomic live revert ran on the R640 under UEFI Secure Boot. Wave 13 is now current (1 lived / 1 in flight / 8 planned: `C13` lived, `C16` in flight). S1 stays 68 of 68. Final catalog moves from 85 to 87 of 134 (1 in flight, 46 planned). HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#529](https://github.com/vikkp/RayNu/pull/529) (`cursor/wave-12-b16-snapshots`) merged to `main` with a regular merge as `3a1b254f913a5fdfdb80e73725af43ac08a971d9`. The audited source HEAD `e1b833680e3d6de7eb3394f4286a0e6d3aee823a` is a parent of that merge.

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #529 (`cursor/wave-12-b16-snapshots`) |
| Merged `main` | `3a1b254f913a5fdfdb80e73725af43ac08a971d9` (regular merge) |
| Audited source HEAD | `e1b833680e3d6de7eb3394f4286a0e6d3aee823a` |
| Live R640 build | SPA / COM2 stamp `build_sha=ddc67aedeb50` |
| CI | pull-request run [`52956530378`](https://github.com/vikkp/RayNu/actions/runs/52956530378) |
| Unsigned EFI | 4,283,904 B, SHA-256 `4441a79665246090725e429950c1b07cd111139eec1ec6d5332e27325daf4b3c` |
| Signed stick | 4,285,472 B, SHA-256 `41ccc4bce4e43703d76c49549b5fc756668ab5f984bc2a8dcac90a5e67ca8e82` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `41ccc4bce4e43703d76c49549b5fc756668ab5f984bc2a8dcac90a5e67ca8e82` |
| Secure Boot | `sbverify`: `Signature verification OK` |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot |
| Running build | `build_sha=ddc67aedeb50`, CI run `52956530378` |

## Stage 1 — C13 offline disk snapshot, `409 snapshotting` guards, revert, and delete

A temporary 64 MiB disk was carved at `off=137440002048` (67,108,864 B).

```
POST /perc/disks/137440002048/snapshots {"name":"c13test","memory":false}
```

returned `snap_id=1`.

While the job was in `state="disk"` (`cancelable: true`), both `POST /perc/pin/137440002048` and `POST /perc/quota/137440002048` were refused with HTTP `409` (`snapshotting`).

The copy ran 67,108,864 / 67,108,864 B at about 10 MiB/s while `raynusrv2` ran, and wrote:

```
boot: B16 snap wr lba=6190268851 match
RAYNU-V-AUDIT: GuestSnapshotCreated id=1 off=137440002048 name=c13test mode=disk_only
```

LBA `6190268851` is `seed_lba - 3`. It sits strictly below B18 `quota_lba=6190268852` and B17 `pin_lba=6190268853`.

```
POST /perc/snapshots/1/revert {"disk_only":true}
```

ran with `cancelable: false`, completed 67,108,864 / 67,108,864 B, and logged `GuestSnapshotReverted`.

```
DELETE /perc/snapshots/1
```

freed the extent (`lba=6190268851 match`, `GuestSnapshotDeleted`). The temporary disk `137440002048` was then deleted.

## Stage 2 — B16 live disk + RAM snapshot and atomic live revert

Guest `raynusrv2` (#3, `off=19327352832`, 2 vCPUs).

### Sentinels

Three sentinels were planted in the running guest:

- a synced disk file `~/b16_disk.txt` holding `BEFORE_SNAP_DISK`
- a RAM-only file `/dev/shm/b16_ram.txt` holding `BEFORE_SNAP_RAM`
- a live background process `sleep 9999` (PID 1029)

### Live snapshot

```
POST /perc/disks/19327352832/snapshots {"name":"live-b16","memory":true}
```

returned `snap_id=2`. The job streamed `state="disk"` (10,240 MiB), then `state="memory"` (2,048 MiB plus the 1 MiB state header), then `state="done"` with `copied_bytes=12885950464` and `total_bytes=12885950464` (12,289 MiB). `raynusrv2` resumed automatically.

### Mutation

After `raynusrv2` was verified running again, all three sentinels were changed: `AFTER_MUTATION_DISK`, `AFTER_MUTATION_RAM`, and `kill -9 1029` (`PID_1029_DEAD`).

### Live revert

```
POST /perc/snapshots/2/revert {}
```

ran with `mode="live"` and `cancelable: false`, streamed disk then memory to `state="done"` (12,885,950,464 / 12,885,950,464 B), and logged:

```
RAYNU-V-AUDIT: GuestSnapshotReverted id=2 off=19327352832 name=live-b16 mode=live
```

Immediately afterward, SSH to `10.99.99.200` verified the atomic rollback of disk, RAM, CPU/VMCS/XSAVE state, and devices:

- `~/b16_disk.txt` read `BEFORE_SNAP_DISK`
- `/dev/shm/b16_ram.txt` read `BEFORE_SNAP_RAM`
- the killed `sleep` (PID 1029) was alive again in RAM
- `nproc` printed `2`
- `current_clocksource` was `tsc`

### Cleanup

The sentinels were removed and `snap_id=2` was deleted (`{"ok":true,"deleted":2}`, `snapshots: []`):

```
boot: B16 snap wr lba=6190268851 match
RAYNU-V-AUDIT: GuestSnapshotDeleted id=2 off=19327352832 name=live-b16 mode=live
```

## Coexistence, SMP, and audit chain

```
boot: B21 cores 0:[0.0] 1:[0.1] ... lock_wait_max_us=1930 recalls=0 steady_wait_max_us=1930 life_wait_max_us=0
```

Overview confirmed the B17 SRAT grid (`c0`/`c1` `raynusrv2`, `c15` watchdog).

`/audit/export.json`: `tip_hash=0x7b159b68ec19388b`, `total=128` (`vmcs=1`, `lifecycle=4`, `other=123`), `chain_ok=true`.

## Scope honesty

1. Signed EFI is 4,285,472 B (4,283,904 B unsigned), cleanly inside the 15 MB ADR-003 cap and Cruzer UEFI Secure Boot, and 91,168 B above the current 4,194,304 B (4 MiB) A7 OTA update slot (SLOT_BYTES), to be addressed in a follow-up PR.
2. Cross-host-reboot snapshot catalog persistence (B16 snap rd), mid-copy cancel (POST /perc/snapshot/cancel), Windows Server 2022 (#4, 4 GiB NVMe/Hyper-V) snapshot/revert, and live revert with an active B18 disk quota were verified by host unit tests rather than separately exercised in this ddc67aedeb50 session.
3. GuestSnapshotCreated / GuestSnapshotReverted / GuestSnapshotDeleted are host-log audit lines outside the chained audit export.

## What this close does not do

**B16 lived. C13 lived.** Wave 12 closed 2026-12-31 (9 of 9 lived: `B10`–`B18`). Wave 13 is now current (1 lived / 1 in flight / 8 planned: `C13` lived, `C16` in flight). S1 stays 68 of 68. Final is 87 of 134 (1 in flight, 46 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
