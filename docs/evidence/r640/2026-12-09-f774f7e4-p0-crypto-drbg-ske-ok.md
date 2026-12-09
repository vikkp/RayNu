# 2026-12-09 — `f774f7e44b2e` P0 crypto iron gates (not an H3 close)

| Field | Value |
|-------|-------|
| Date (CT) | 2026-12-09. Boot 1 guest RTC 10:46 AM America/Chicago (`2026-12-09T16:46:58 UTC`). Boot 2 guest RTC 11:01 AM (`2026-12-09T17:01:52 UTC`) |
| Operator | lab session on `raynusrv1` |
| Host | D0324Y2 / `raynusrv1` |
| Boot method | USB, label `RAYNUV`, same stick for Boot 1 and Boot 2 |
| Branch | `cursor/p0-crypto-drbg-ske-hardening-08a2` (PR #454) |
| Source | `f774f7e44b2e3b17da1b01af9947edba1cfe619d` |
| COM2 | `build: sha=f774f7e44b2e run=47919486743` |
| CI | push run `47919486743`, 101 checks green |
| Page | `https://10.99.99.201:8443/` |
| Guest | Ubuntu 26.04 LTS, `raynusrv2`, autostart, 2 vCPUs, 16 of 16 host cores online |
| Signed SHA256 | not recorded |
| Release | not a tag. GitHub Latest stays `v0.1.8-wave8-closed`. H3 stays planned. S1 stays 67 of 68 |

Three Nindak gates passed on this EFI. This note does not close H3 or Wave 9.

Raw captures, both full scrollbacks:

- Boot 1: [`2026-12-09-f774f7e4-boot1-com2.log`](2026-12-09-f774f7e4-boot1-com2.log)
- Boot 2: [`2026-12-09-f774f7e4-boot2-com2.log`](2026-12-09-f774f7e4-boot2-com2.log)

## Gate 1 — CSPRNG

Both boots printed this line before `ExitBootServices`:

`boot: csprng efi_rng=1 rdseed=1 rdrand=0 tcg_fallback=0 ok=1`

## Gate 2 — legacy cleartext, wipe, pinned TLS 1.2 Redfish

Boot 1 read the legacy Wave 8 sector:

`boot: F3 idrac rd lba=6190268887 legacy-v1-cleartext`

The page showed `Saved 10.99.99.24:443 user root disk unpinned legacy-v1-cleartext cert 7582c77ddfa87309`. Persist was unchecked. An earlier poll printed `boot: F3 redfish err=timeout`. The live TLS 1.2 poll then succeeded:

`RAYNU-V-AUDIT: HardwareThermal max_c=23 health=0`

`RAYNU-V-AUDIT: HardwarePsu ok=2/2 health=0`

`boot: F3 redfish ok temps=4 max_c=23 fans=16 max_rpm=5640 psus=2/2 watts=166`

A RAM-only save (Persist unchecked) used the leaf SHA-256 pin `7582c77ddfa873091399c64b7f23960706b7b1d1feb707620ecb2b61cb92e791`:

`boot: F3 idrac wr lba=6190268887 match`

The page then showed `Saved 10.99.99.24:443 user root RAM pinned cert 7582c77ddfa87309`.

Boot 2 is the same USB stick. The read line is `boot: F3 idrac rd lba=6190268887` with no `legacy-v1-cleartext`, and the boot did not start an unconfigured poll. A RAM-only save of the same real pin wrote:

`boot: F3 idrac wr lba=6190268887 match`

`RAYNU-V-AUDIT: HardwareThermal max_c=24 health=0`

`RAYNU-V-AUDIT: HardwarePsu ok=2/2 health=0`

`boot: F3 redfish ok temps=4 max_c=24 fans=16 max_rpm=5760 psus=2/2 watts=166`

`health=0` is OK.

## Gate 3 — one flipped hex digit

The pin's last digit was changed from `e791` to `e790`:

`7582c77ddfa873091399c64b7f23960706b7b1d1feb707620ecb2b61cb92e790`

RAM-only Save and Poll. COM2 printed `boot: F3 redfish err=tls`. The operator recorded 2 of 2 polls rejected. The raw Boot 2 log repeats that line. The page showed `Redfish tls` and `Saved 10.99.99.24:443 user root RAM pinned cert 7582c77ddfa87309 · tls`.

## What both boots also printed

`boot: B21 host cores online=16 of 16`

`boot: B7 guest slot 0 vcpus=2`

`boot: B5 autostart start off=19327352832`

Linux: `smp: Brought up 1 node, 2 CPUs`. Boot 1 then printed `clocksource: Switched to clocksource tsc-early`. Boot 2 printed `tsc: Refined TSC clocksource calibration: 2095.077 MHz` and `clocksource: Switched to clocksource tsc`.
