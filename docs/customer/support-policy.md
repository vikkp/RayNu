# Releases and support

This is what a Shipment 1 customer gets for a year. The terms were accepted 2026-11-07. It does not add a feature on the page.

## A release

A supported release is a git tag. The tag names one signed `r640-hypervisor.efi`, its SHA256, and the build line the page shows: `build <sha> · CI <run>`.

The current release, and the rollback a new flash returns to, is [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). GitHub Latest is that tag. The attached EFI is `build: sha=ef68e1c6094e run=48376799739`, SHA-256 `4f90eb39b6d446a0f7d0b063a92352f41637718b08cfa76ba133e07b6229eabd`. A rebuild of the tag commit does not stamp `ef68e1c6094e`. Previous rollback is [`v0.1.8-wave8-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.8-wave8-closed). S1 is 68 of 68 lived. Wave 10 is current. A wave number is the tag's minor number.

The image that lived the Wave 8 close on the R640 was built from `5c3b0cb80170e34db4d4d83da30498daded2e46c`, CI run `47646315215`. COM2 printed `build: sha=3eb66d164c5e run=47646315215`. That stamp is the pull-request merge of the source, not the branch tip. The CI artifact SHA256 is `dbcd3459eee00576321417e41470602f74fbcc4966beeeaf2a6ca66c8b7281bd`. The signed SHA256 of that stick was not recorded. A rebuild of this tag stamps its own build line and does not stamp `3eb66d164c5e`. The release attaches that CI artifact, not a rebuild.

The image that lived the Wave 7 close on the R640 is `4a5e0013e7eeea6eddea495c4f73f3f200218699`, CI run `47597904659`. The page showed `build 4a5e0013e7ee · CI 47597904659`. The CI artifact SHA256 is `a813ec1e175e15625f40176b53bc3d459325ec34ec5b721d48a014a9e7678646`. The signed SHA256 of that stick was not recorded. A rebuild of that tag does not stamp `4a5e0013e7ee`. Its tag is `v0.1.7-wave7-closed`.

The image that lived B6 is `4f581a4dcd93`, CI run `44174137515`. The signed SHA256 of that stick was not recorded. Its tag is `v0.1.7-b6`.

The image that lived Wave 6 is `4e327820e039`, CI run `42384654720`, signed SHA256 `1101880eb670530ee3e23a5499cc9b0a2ac5579954c755dbe455fa9aa2b1995a`. Its tag is `v0.1.6-wave6-closed`.

Older tags stay available. They are not Latest:

| Tag | Build |
|-----|--------|
| `v0.1.7-wave7-closed` | `4a5e0013e7ee` |
| `v0.1.7-b6` | `4f581a4dcd93` |
| `v0.1.6-wave6-closed` | `4e327820e039` |
| `v0.1.0-wave-5-closed` | `9516e470` |
| `v0.1.0-m8-9-lan` | `0d865c7f` |
| `v0.1.0-m8-8-ubuntu` | `c3a70e62` |
| `v0.1.0-everest-closed` | `f72b4276` |

You install a release from the page. **Keep this slot** arms the next boot to save the file you are running as `EFI/BOOT/BOOTX64.OLD` and to boot the new file after that. **Roll back** puts `BOOTX64.OLD` back on the boot after that. That pair is the rollback. There is no separate patch file.

## Cadence

A new tag is cut when a fix for a lived Shipment 1 row is ready to support, and that image has booted on our R640. We do not ship on a calendar month. We do not ask a customer to follow every commit.

## The year

The year is twelve months from the date of the tag you install.

During that year you get:

- A fix that makes a lived Shipment 1 row work again on the [support matrix](support-matrix.md), delivered as the next tagged image.
- The install, cabling, port-role, operator, and support-matrix documents kept true for that tag.
- The rollback above, to the previous signed file.

During that year you do not get:

- A promise that a later wave ships inside the year. New rows ship when they are lived, as a new tag, and that tag starts its own year when you install it.
- Hardware the support matrix does not list. Today that includes a PowerEdge R650 or R660, a Windows guest, a cluster, and one cable for the page and the guests.
- A clock on a reply, a night-and-weekend rotation, or a visit to the rack.
- Someone else to press Keep, Roll back, or change iDRAC NIC Selection for you.

## How to ask

Write to [namaskaar@raynuv.com](mailto:namaskaar@raynuv.com). Include the build line from the page, the support-matrix row, and what the page showed. We answer as ourselves, on that mailbox.

## After the year

The image you installed keeps running. The stick still has the previous file if you kept one. Fixes after the year are a new tag. Installing that tag starts a new twelve months.
