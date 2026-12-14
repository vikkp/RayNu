# Support matrix

What Shipment 1 runs on. A row marked supported has booted on the lab R640. Anything else is outside this shipment, not a promise for a later chassis.

## Supported in Shipment 1

| Piece | What shipped | Lab evidence |
|-------|----------------|--------------|
| Server | Dell PowerEdge R640, Xeon Silver 4110, 16 physical cores, 2 sockets, x2APIC | `boot: B21 host cpus logical=32 enabled=32 cores=16 packages=2 threads_skipped=16 x2apic=1 use=16` and `boot: B21 host cores online=16 of 16` |
| Management NIC | Broadcom BCM5720 LOM port 3, PCI `01:00.0`, TCP 8443, TLS 1.3 | iDRAC Dedicated and LOM3 both tested. The record is [iDRAC NIC Selection](idrac-nic.md) |
| Guest NIC | Broadcom BCM5720 LOM port 4, PCI `01:00.1`, virtio-net MSI-X | Guest traffic on that jack. The jacks are [Cabling](cabling.md) |
| Storage | Dell PERC H740P Mini, PCI `18:00.0`, spare virtual disk RAYNU-SPARE. The PERC H840 in slot 1 is unused | Guest disk on the spare. The H840 is not opened |
| Firmware | One signed `r640-hypervisor.efi` | UEFI Secure Boot custom `db`, certificate `CN=RayNu-V Secure Boot` |
| Guests | Ubuntu 26.04 LTS and Alpine Linux. Two guests at once. Multi-vCPU on real host cores. Stable TSC and ACPI PM timer | B6 two guests, B7 / B8 / B21 vCPUs on host cores, B9 `src=pmtmr` |
| Management | The page on TCP 8443 | Operator sign-in, address, certificate, audit export |

Reference lived builds. GitHub Latest is `v0.1.8-wave8-closed` until `v0.1.9-wave9-closed` is cut. That tag is not pushed. Wave 9 lived on `ef68e1c6094e` (CI `48376799739`, CI artifact SHA256 `4f90eb39b6d446a0f7d0b063a92352f41637718b08cfa76ba133e07b6229eabd`). A rebuild of the tag commit does not stamp `ef68e1c6094e`. The Wave 8 iron source is `5c3b0cb80170` (CI `47646315215`, COM2 `3eb66d164c5e`, CI artifact SHA256 `dbcd3459eee00576321417e41470602f74fbcc4966beeeaf2a6ca66c8b7281bd`). Previous rollback `v0.1.7-wave7-closed` (`4a5e0013e7ee`, CI `47597904659`). Older `v0.1.7-b6` (`4f581a4dcd93`, CI `44174137515`). Wave 7 iron: B21 `caf9ad37a9c4`, B9 `bd75a134e47e`. Wave 6 close is `v0.1.6-wave6-closed` (`4e327820e039`, CI `42384654720`).

## Not in this shipment

These were not booted. They are not supported.

| Piece | Where it stands |
|-------|-----------------|
| Dell PowerEdge R650, R660 | Not booted |
| Broadcom BCM57416, Intel X710 | Not booted |
| Dell PERC H750, PERC H840 as a guest disk, NVMe as the guest disk | Not the Shipment 1 disk. The lab H840 stays unused |
| iDRAC Shared with Failover | Not used. Dedicated and LOM3 were both tested. The record is [iDRAC NIC Selection](idrac-nic.md) |
| 10GbE, VLAN, bond, one cable for page and guests | Not the cabling in [Cabling](cabling.md) |
| Windows guests | Not booted |
| A cluster, live migration, or a second controller | Not Shipment 1 |

Guest Linux prints `secureboot: Secure boot disabled`. That line is the guest firmware. It does not mean the host Secure Boot switch is off.
