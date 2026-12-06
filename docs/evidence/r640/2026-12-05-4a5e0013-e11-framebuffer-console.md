# 2026-12-05 — `4a5e0013e7ee` E11 lived

| Field | Value |
|-------|-------|
| Date (CT) | 2026-12-05, 8:40 PM, America/Chicago |
| Operator | lab session on `raynusrv1` |
| Host | D0324Y2 / `raynusrv1` |
| Boot method | USB, label `RAYNUV`, first F11 of this file |
| EFI path | `\EFI\BOOT\BOOTX64.EFI` |
| Branch | `cursor/wave-7-e11-framebuffer` |
| EFI | `4a5e0013e7eeea6eddea495c4f73f3f200218699` |
| CI | push run `47597904659`, 50 checks green |
| Page | `https://10.99.99.201:8443/` |
| Guest | Guest 3, Ubuntu 26.04 LTS, `raynusrv2`, autostart at `off=19327352832` |
| Signed SHA256 | not recorded |
| Release | not a tag. GitHub Latest stays `v0.1.7-b6` |

E11 lived on this boot. Wave 7 closed. Wave 8 is current.

## COM2

The identity line was `build: sha=4a5e0013e7ee run=47597904659`.

The framebuffer was mapped when the guest machine was built:

`boot: E11 gop fb gpa=0xe0000000 hpa0=0x1a6600000 hpa1=0x1a6800000 1024x768x32`

Linux kept that window and brought a console up on it:

- `efi: Remove mem25: MMIO range=[0xe0000000-0xe03fffff] (4MB) from e820 map`
- `simple-framebuffer simple-framebuffer.0: [drm] fb0: simpledrmdrmfb frame buffer device`
- `getty@tty1.service` started. The kernel command line stayed `console=ttyS0`.

The keyboard bound as the ACPI device:

- `i8042: PNP: PS/2 Controller [PNP0303:PS2K] at 0x60,0x64 irq 1`
- `serio: i8042 KBD port at 0x60,0x64 irq 1`
- `input: AT Translated Set 2 keyboard as /devices/platform/i8042/serio0/input/input3`
- `i8042: PNP: PS/2 appears to have AUX port disabled`

The same boot read the datastore table: `boot: C4 disk table rd lba=6190268889 n=2 start=8589934592`. Ubuntu reached `raynusrv2 login:` on `ttyS0`.

## Page

The page stamp was `build 4a5e0013e7ee · CI 47597904659`. Guest 3 was running: `linux_iso 10240 MiB @18432`, 2 CPUs.

Guests loaded the datastore without another reload. The line was `VD 1 total 2.9 TiB used 20.0 GiB free 2.9 TiB gap 2.9 TiB`. The rows were `10.0 GiB @8192 MiB max 10240 MiB` and `10.0 GiB @18432 MiB max 3000056 MiB`, summary on the left and the three buttons on the right. The running disk's buttons were gray. ISO status read `No ISO yet`.

Activity, **Connect display**, status **Display live**. The canvas painted `raynusrv2 login:` from `fb0`. Typing `vikkp` and the password on the canvas reached `vikkp@raynusrv2:~$` on that same canvas, with the Ubuntu 26.04 welcome text above the prompt.
