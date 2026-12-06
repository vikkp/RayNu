# 2026-12-06 — `3eb66d164c5e` Wave 8 lived (F3, F4, F5)

| Field | Value |
|-------|-------|
| Date (CT) | 2026-12-06, 6:29 AM boot, 6:36 AM poll, America/Chicago |
| Operator | lab session on `raynusrv1` |
| Host | D0324Y2 / `raynusrv1` |
| Boot method | USB, label `RAYNUV`, first F11 of this file |
| EFI path | `\EFI\BOOT\BOOTX64.EFI` |
| Branch | `cursor/wave-8-hardware` |
| Source | `5c3b0cb80170e34db4d4d83da30498daded2e46c` |
| EFI stamp | `3eb66d164c5ee65d2627f5128c352831cb25fde6` |
| CI | pull-request run `47646315215`, 50 checks green |
| Page | `https://10.99.99.201:8443/` |
| Guest | Ubuntu 26.04 LTS, `raynusrv2`, autostart at `off=19327352832` |
| Signed SHA256 | not recorded |
| CI artifact SHA256 | `dbcd3459eee00576321417e41470602f74fbcc4966beeeaf2a6ca66c8b7281bd` |
| Release | GitHub Latest `v0.1.8-wave8-closed`. A rebuild of the tag does not stamp `3eb66d164c5e`. Previous rollback `v0.1.7-wave7-closed` |

F3, F4, and F5 lived on this boot. Wave 8 closed. Wave 9 is current. The 72-hour soak is not started.

The banner `build: sha=3eb66d164c5e run=47646315215` is the pull-request merge of `5c3b0cb8` into `92e79941`. CI compiles that merge, so the stamp is not the branch tip. The push run of the same source is `47646311364` and would have stamped `5c3b0cb80170`.

## COM2

Identity: `build: sha=3eb66d164c5e run=47646315215`.

F4, before ExitBootServices:

`boot: F4 hw topo dimms=4/24 ram_mib=65536 numa=2 slit=1 (ADR-005)`

The boot audit for that count was `HardwareDimm pop=4/24 gib=64`, split across the USB durable-LUN lines.

The iDRAC sector was empty at boot: `boot: F3 idrac rd lba=6190268887`.

After **Save iDRAC** and the poll:

`boot: F3 idrac wr lba=6190268887 match`

`RAYNU-V-AUDIT: HardwareThermal max_c=29 health=0`

`RAYNU-V-AUDIT: HardwarePsu ok=2/2 health=0`

`boot: F3 redfish ok temps=4 max_c=29 fans=16 max_rpm=5760 psus=2/2 watts=177`

`health=0` is OK. Warning is 1 and Critical is 2.

Two SPA handshakes reset before that poll (`HOST-NIC TLS handshake fail` on slot 0 and slot 3, then TCP RST from port 8443). The page still saved and the Redfish lines above still printed. Ubuntu stayed at `raynusrv2 login:` on `ttyS0`.

## Page

Overview, Hardware:

`Thermal 4 max 29C · fans 16 · PSU 2/2 · 177 W`

`4/24 DIMMs · 64 GiB · 2 NUMA · A1 16 GiB 2666 MT/s, A2 16 GiB 2666 MT/s, B1 16 GiB 2666 MT/s, B2 16 GiB 2666 MT/s · node 0 cpu 16 ram 32 GiB 10/21; node 1 cpu 16 ram 32 GiB 21/10`

Temperatures: CPU1 28C, CPU2 29C, System Board Inlet Temp 14C, System Board Exhaust Temp 25C.

Fans on screen included System Board Fan1A 5640 rpm, Fan1B 5520 rpm, Fan2A 5520 rpm, Fan2B 5400 rpm, and Fan3A 5640 rpm. The summary counted 16. COM2 `max_rpm=5760` is the fastest of that set.

Power: PS1 Status 156W, PS2 Status 0W. Both supplies were present and healthy. The chassis reading is 177 W. PS2 at 0 W is the redundant supply sitting idle.

Events: `dimm 4/24/64 · thermal 29/0/0 · psu 2/2/0`.

Saved target: `10.99.99.24:443` user `root`, leaf certificate `7582c77ddfa87309`. The password field was empty after the save.
