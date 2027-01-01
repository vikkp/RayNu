# RayNu-V Operator Manual

Day-to-day work happens in the browser at `https://<management-address>:8443/`. Reload the page until it answers. You do not need a serial console to see that the host is up, that a guest is running, or that an update has been saved. The [Operator CLI](#operator-cli-raynu) runs many of the same tasks from a terminal on your own machine.

Last updated 2027-01-01. This manual covers what has been verified on the lab Dell PowerEdge R640: Shipment 1, the Wave 11 port roles, the Wave 12 guest features `B10`, `B11`, `B12`, `B13`, `B14`, `B15`, `B16`, `B17`, and `B18`, the Wave 13 thin provisioning `C12`, datastore snapshots `C13`, disk export and import `C14`, scheduled backup `C15`, disk health `C16`, and NFSv3 datastore `C19`, the Wave 14 operator CLI `E13` and session security `E10`, and Wave 16 FinOps metering `G5`. Addresses, guest numbers, and build IDs in the examples come from that lab.

> The [Support Matrix](support-matrix.md) and [Releases & Support](support-policy.md) describe the tagged Shipment 1 release, `v0.1.9-wave9-closed`. The Wave 11, Wave 12, Wave 13, Wave 14, and Wave 16 features in this manual, and the workspace layout, come from later builds on `main`. They are not in that tag yet.

To bring up a new host, start with the [Install Guide](install.md) and [Cabling](cabling.md).

## Access and Sign In

Open `https://<management-address>:8443/`. The page is HTTPS only.

### Sign in with an operator account

When the host has a saved operator account and your browser is not signed in, the host answers `401` and a sign-in bar opens by itself under the status tiles. The **Operator** field is already filled in. Type the password and press Enter, or press **Sign in**.

A wrong password leaves `Sign-in refused` in the top bar until you try again. You can also sign in from **Configure → Access & TLS**.

### Operator security (`E10`)

The host keeps up to **8** concurrent operator sessions. A second sign-in from another browser or from `raynu` does not end the first session.

Idle timeout defaults to **30** minutes and absolute lifetime to **480** minutes. You can change those under **Configure → Access & TLS**: idle **5–1440** minutes, absolute **15–10080** minutes, and the absolute value must be at least the idle value. After 15 seconds without a pointer or key event, background polls send `X-Raynu-Idle: 1` so they do not extend the idle timer.

**Sign out** ends the current session (`POST /auth/logout`). **Sign out all** ends every session (`POST /auth/logout/all`).

Five failed sign-in attempts lock `POST /auth/login` for **300** seconds. The page shows the lock and the retry time. Existing sessions keep working during the lock.

Optional RFC 6238 TOTP uses a 6-digit code every 30 seconds. Enroll from the Operator card, confirm with a current code, and disable with the password and a current code. TOTP needs a synced host clock. After TOTP is on, password-only sign-in asks for the code. Interactive TOTP sign-in is currently browser and REST API only; `raynu login` sends the username and password only, with no TOTP prompt or flag.

### Sign in with a token

A host that uses the `EFI/RayNu/auth.token` file on its boot partition, and has no saved operator account, does not show the sign-in bar. Open **Settings ▾** in the top bar, paste the value into **Bearer token**, and press **Save token**.

On a new host with neither, the page opens with the bring-up login. Save an operator account under [Operator account](#operator-account) before you rely on that host.

### Read the build line

**Overview → Host & Compute** shows the running image as `build <sha> · CI <run>`. The run number links to the CI run that built it. Include this line in any support request.

## Workspace Layout

The Navigator rail on the left holds every page.

| Page | What it is for |
|------|----------------|
| Overview | Build, clock, address, port roles, hardware, and link state |
| Guests | Create, run, configure, and clone guests |
| Datastore | Carve, grow, install onto, and delete disks |
| Install Media | Upload, verify, and clear the ISO |
| Console & Activity | Guest display and serial console, host log, audit export |
| Configure | Network, access, TLS, iDRAC, and firmware update |

Each guest appears under **Guests** in the rail. A green dot means running and an amber dot means paused. A saved display name replaces the rail label. Otherwise a guest with a connected agent shows its hostname, and other guests show `#id`, type, and disk size.

### Status tiles

Four tiles stay above every page: **Host** (the server answers), **RayNu-V** (the hypervisor is running), **Guest** (how many guests run), and **Install media** (the staged ISO). While an ISO upload is running, the **Install media** tile shows live progress as `Uploading ...` and restores its normal staged-ISO state when the upload finishes. The result of your last action appears in the top bar.

### Hardware and ports

The **Hardware** panel on Overview shows DIMM population, total RAM, and NUMA nodes. With iDRAC configured it also shows temperature, fans, power supplies, and watts. Open **Lists** for each sensor and **Events** for recorded hardware events.

Inside that panel, the **Storage** summary badge shows disk and controller health from iDRAC Redfish. Clicking the badge opens **Datastore**.

Below that, Port 3 and Port 4 show their role (`SPA` or `Guest LAN`), MAC, link speed, duplex, and how often the link changed. By default LOM 3 carries management and LOM 4 carries guests. The **Host & Compute** panel confirms this as `This boot: dual LOM 3 mgmt / LOM 4 guest`.

## Datastore and Install Media

Guest disks and install media live on one virtual disk of the `PERC H740P`. Each guest gets its own carved disk. RayNu-V never hands a guest the whole virtual disk and never writes to a virtual disk you have not attached.

### ISO Library

The ISO Library holds one ISO at a time, stored at the high end of the PERC virtual disk. It survives a host reboot.

1. Open **Install Media** and drop or choose an `.iso` file.
2. Press **Upload ISO**. The top bar shows progress, rate, and time left. The **Install media** tile also shows `Uploading ...` until the upload finishes, then returns to the staged ISO. **Pause** stops the upload, and **Resume ISO** continues it with the same file, even after a reload.
3. When the upload finishes, the page shows the SHA-256 of the stored file. Press **Copy** and compare it with the published checksum before you install.
4. To stage a different ISO, press **Clear ISO** first. Clearing the ISO leaves guest disks alone.

```bash
sha256sum ubuntu-26.04-live-server-amd64.iso
```

### Disks

The top line of **Datastore** shows total, used, and free space, and the largest free gap.

| Control | What it does |
|---------|--------------|
| **Carve disk** | Creates an empty disk of the size in **MiB** (64 MiB minimum). The disk then appears on **Guests**. |
| **Grow** | Enlarges a disk in place. Enter the new total size, up to the `max` on the row. Disks cannot shrink. Extend the partition and filesystem inside the guest afterward. |
| **Install ISO** | Boots the staged ISO with this disk attached and opens the console. The installer can overwrite what is on the disk. |
| **Delete** | Removes the disk after you confirm, along with its saved CPU/RAM profile, seed, pin, quota, custom display name, and armed Tools ISO state. Deleting a disk also clears any saved scheduled backup target pointing to it. |

Above the disk list, a CLI hint banner reads **Export or import a stopped disk with the CLI** and shows the `raynu disk export` / `raynu disk import` forms (`C14`). Export and import work on a stopped disk in `raw`, `qcow2`, or `VMDK` format and run from the [Operator CLI](#operator-cli-raynu), not from a page button.

### Thin provisioning (C12)

**Datastore** shows a **Thin Provisioning** card above **Disk & Controller Health**. With no pool it reads **No thin pool**. Enter **Pool MiB** and press **Create thin pool** to reserve one hidden pool extent on the attached virtual disk. Enter **Virtual MiB** and press **Carve thin disk** to create a thin disk; it appears on **Guests** like any other disk and its Datastore row carries a **THIN** tag. **Delete thin pool** asks for confirmation and is refused while thin disks exist.

A thin disk presents its full virtual size to the guest but takes space from the pool only as the guest writes, in 1 MiB slabs. Thin disks may together promise more than the pool holds (virtual overcommit). The card line shows `Pool <MiB> · allocated <MiB> / virtual <MiB> · overcommit <pct>%`, each thin disk shows `THIN @<off> MiB · <allocated> / <virtual> MiB`, and the line adds **80% WARN** or **95% FULL** as the pool fills. Watch that line: a full pool refuses further guest writes.

The page uses `GET /perc/thin` (passive, `X-Raynu-Idle: 1`), `POST /perc/thin/pool`, `POST /perc/thin/pool/delete`, and `POST /perc/thin/disks`. Refusals: `409 busy` on pool delete while thin disks exist, and `409 thin` on **Grow**, **Template**, **Clone**, **Snapshots**, and the C14 CLI chunk export/import of a thin disk. Thick disks are not affected: creating, filling, or deleting a pool leaves existing disks and their guests untouched.

### Scheduled backup (C15)

**Datastore** renders a **Scheduled Backup** card between **Thin Provisioning** and **Disk & Controller Health**.

| Field | What it does |
|-------|----------------|
| **Target IP** | IPv4 address of the HTTP receiver. |
| **Port** | Receiver port. The form starts at `9000`. |
| **Path** | Request path, default `/backup/disk.raw`, up to 96 bytes. |
| **Token** | Optional bearer token, up to 96 bytes. Once stored it is masked as a `saved` placeholder and never returned in cleartext by `GET /perc/backup`. |
| **Disk** | Tail thick datastore disks only. Slot 0 / `off=0` and thin disks are refused. |
| **Interval** | `0` for manual-only, or `15`–`10080` minutes. |
| **Enabled** | Checkbox that arms the saved schedule. |

Buttons: **Save backup**, **Run backup now**, and **Cancel backup**.

The host streams the raw disk in 16 KiB slices over plaintext HTTP PUT on LOM 3 with `X-Raynu-Disk-Off` and an optional `Authorization: Bearer` header. It computes an incremental SHA-256, shown in the card status line and in `GET /perc/backup` `last_sha256`. Configuration persists in the CRC32-protected `RAYNUBKP` sector (`seed_lba - 5`). Running, cloning, snapshotting, thin, and missing disks are refused. While a backup is streaming, concurrent delete, grow, install, clone, snapshot, guest start, or C14 disk transfer on that disk is refused with `409 backing_up`.

### NFSv3 datastore (C19)

**Datastore** renders an **NFSv3 Datastore** card below **Scheduled Backup** and above **Disk & Controller Health**.

| Field | What it does |
|-------|----------------|
| **Host IP** | IPv4 address of the NFS server. |
| **Export path** | Export path, default `/export`, must start with `/`, up to `96` bytes. |
| **NFS Port** | `0` resolves via Portmapper v2 TCP port `111` or defaults to `2049`. |
| **Mount Port** | `0` resolves via Portmapper v2. |

Buttons: **Save NFS**, **Mount**, **Refresh**, **Unmount**, **Create file** (input placeholder `filename`), and per-file **Delete**.

The host uses RFC 1813/5531 stateless NFSv3 + MOUNT v3 over LOM 3 TCP using privileged local source ports `700`–`955` (compatible with default enterprise `secure` NAS exports), streams `8 KiB` `READ`/`WRITE(FILE_SYNC)` slices with incremental SHA-256 and `COMMIT` for `POST /perc/nfs/export-disk` and `POST /perc/nfs/import-disk`, supports `POST /perc/nfs/files/rw` up to `4096` bytes, persists settings in the CRC32-protected `RAYNUNFS` sector (`seed_lba - 6`), and refuses concurrent delete, grow, install, template, clone, snapshot, guest start, backup, or C14 transfer on a disk while an NFS transfer is active (`409 nfs_busy`).

### iSCSI SAN (MPIO) (C18)

**Datastore** renders an **iSCSI SAN (MPIO)** card below **NFSv3 Datastore** and above **Disk & Controller Health**.

| Field | What it does |
|-------|----------------|
| **Target IQN** | Target IQN, up to `96` bytes. |
| **Path 0 IP** | IPv4 address of the first portal. |
| **Path 0 Port** | Portal port, default `3260`. |
| **Path 1 IP** | Optional second portal for dual-path MPIO. |
| **Path 1 Port** | Second portal port, default `3260`; `0` for single-path. |
| **LUN** | `0`–`16383`. |
| **Policy** | `failover` or `round_robin`. |
| **CHAP User** | Up to `48` bytes. |
| **CHAP Secret** | Password input up to `48` bytes. Masked as `saved` once stored and never returned by `GET /perc/iscsi`. User and secret must either both be set or both be empty. |

Buttons: **Save iSCSI**, **Discover**, **Login**, **Probe**, and **Logout**.

The host is a native RFC 7143 initiator over LOM 3 TCP using ephemeral local ports `61440`–`65533`, default initiator IQN `iqn.2026-09.io.raynu:r640`, RFC 1994/1321 MD5 CHAP (refusing silent downgrade to `AuthMethod=None`), `SendTargets=All` discovery (up to `16` target portals), dual-path MPIO with automatic failover retry on path loss and NOP-Out / reconnect recovery via **Probe**, `8 KiB` SCSI `READ`/`WRITE` (`R2T` + `Data-Out`, `SYNCHRONIZE CACHE(10)` on export) slices for `POST /perc/iscsi/export-disk` and `POST /perc/iscsi/import-disk`, `POST /perc/iscsi/rw` up to `4096` bytes, persisted in the CRC32-protected `RAYNUISC` sector (`seed_lba - 7`). Saving config or running discovery while logged in returns `409 logged_in`; concurrent delete, grow, install, template, clone, snapshot, guest start, backup, C14 transfer, or C19 NFS transfer on a disk held by iSCSI returns `409 iscsi_busy`.

### Match a disk to its guest

Datastore rows name disks by their offset on the virtual disk. The same number follows `@` on the guest row.

| Where | Example |
|-------|---------|
| Datastore | `12.0 GiB @69633 MiB max …` |
| Guests | Row `5`, `linux_iso 12288 MiB@69633` |

Guest numbers follow disk order and can shift when you carve or delete a disk. Use the offset to be sure.

Datastore rows also show a guest badge, `#<id> · <name>`. The name prefers the saved operator display name, then the guest agent hostname, the cloud-init seed hostname, or the catalog name. The badge adds `(Windows)` or `(Template)` when those apply. The `@<MiB>` offset remains the stable identifier across renumbering.

### Disk and controller health (C16)

**Datastore** renders the **Disk & Controller Health (iDRAC Redfish)** panel. It lists controllers, virtual disks, and physical drives. Each drive row shows status, predictive failure, SSD life, rebuild progress, and health.

When iDRAC is not configured, the panel shows **Configure iDRAC**, which opens **Configure → iDRAC**. **Poll iDRAC now** asks the host to refresh storage telemetry.

The page reads this data from `GET /host/hardware` (`.redfish.storage`). Background polls send `X-Raynu-Idle: 1`, so they do not extend the E10 idle session.

### Protection guards

| Disk state | Blocked |
|------------|---------|
| Running or paused | Grow, Install ISO, Delete |
| Template | Grow, Install ISO, Delete. Press **Untemplate** on Guests first. |
| Cloning (source or destination) | Grow, Install ISO, Delete. A destination left behind by an interrupted clone can be deleted. |
| Autostart (**Boot next**) | Delete. Press **Clear boot-next** first. |

## Creating and Operating Guests

Press **+ Create Guest** on **Guests**, choose **Linux ISO** or `windows_iso`, set **Disk MiB**, **RAM MiB**, and **CPU**, and press **Create guest**. RayNu-V carves the disk and boots the staged ISO immediately. Stage the ISO first.

A Linux guest accepts `2048`–`16384` MiB of RAM in even steps. The form starts at `2048` MiB and `1` CPU. Choosing **Linux ISO** after `windows_iso` puts RAM back to `2048` when it is `4096`, and CPU back to `1` when it is `2`. A RAM or CPU value other than those defaults uses one of the 8 saved CPU/RAM profiles.

Up to four guests run at once. A paused guest keeps its slot.

### Guest controls

| Control | What it does |
|---------|--------------|
| **Start** | Boots the guest from its disk. |
| **Stop** | Cuts power at once. Use it when a clean shutdown does not work. |
| **Pause** / **Resume** (`B10`) | Freezes the guest in memory and continues it later. Other guests keep running. Pause is refused while guest firmware is still running. Shut down and Reboot are refused while paused. |
| **Shut down** / **Reboot** | Asks the guest to power off or restart cleanly. With the guest agent connected (`B11`) the request goes through the agent. Otherwise it uses the ACPI power button (`B4`). |
| **Sync time** (`B11`) | Sets the guest clock from the host clock. Shown only while the agent is connected. |
| **Boot next** (`B5`) | Starts this guest automatically when the host boots. **Clear boot-next** removes it. |
| **Console** | Shown on a running guest. Switches to **Console & Activity → Display & Serial**, selects that guest's running slot, and starts the live display. |
| **Mount Tools** / **Eject Tools** | Attaches or detaches the embedded read-only RayNu Tools ISO (`POST /perc/guests/disk/{off}/tools/mount` and `/unmount`). On a Linux guest the ISO attaches on the next Start, or after a reboot if the guest is already running. Mount `/dev/disk/by-label/RAYNUTOOLS` and run `install-linux.sh`. On a Windows guest the ISO hot-inserts or ejects on the ATAPI CD-ROM. Run `D:\install-windows.ps1`. Mount and eject are refused with `409 snapshotting` while a snapshot is active. The buttons are not shown on templates or disks being cloned. |
| **Rename** | Prompts for a 1-22 character printable ASCII operator display name (`POST /perc/guests/name`). Empty input clears the name. Saved names persist across host reboots in the PERC high-metadata reserve (`RAYNUNAM`) and appear in the left sidebar, the Guests list, the full-screen console hover bar, and Datastore disk badges. The top bar shows `Name saved` or `Name cleared`. |
| vCPU selector | Sets `1` to `4` vCPUs for the next Start. Available while the guest is stopped. |

A connected agent adds the hostname to the row and shows `RUNNING · AGENT` with the guest's IP address. The line under the guest list gives the reason the last guest stopped.

**Boot next** starts one guest per host boot, the first one on the saved list. Start any others from the page. On the lab R640 that guest is Guest 3, Ubuntu, and it was running while the hypervisor image was staged.

### CPU pinning and NUMA placement (`B17`)

**Overview → CPU & NUMA Placement** shows each host core, grouped by NUMA node. On the lab R640 that is two sockets. The watchdog core is marked and is not used for guests.

On a stopped guest, press **Pin / NUMA**. The drawer offers three modes:

| Mode | What it does |
|------|----------------|
| **Auto (NUMA-aware)** | Places vCPUs on the socket that holds most of the guest's memory when that socket has free cores. |
| **Socket / NUMA Node** | Keeps the guest on one node. A node with no usable cores cannot be selected. |
| **Explicit Cores** | Keeps the guest on the cores you check. The watchdog core cannot be checked. |

**Save** stores the choice for that disk. It applies on the next Start. **Reset to Auto** clears it. Up to 16 policies are stored on the PERC virtual disk, one per datastore disk. A disk with no saved policy uses Auto.

Host core 0 always runs one vCPU. If a pin leaves core 0 outside the guest's cores and no other guest can run there, one vCPU of the pinned guest stays on core 0. When an unpinned guest is running, that guest can take core 0 and the pinned vCPU moves to its own cores.

`GET /perc/topology` returns the nodes, cores, watchdog core, and the vCPUs on each core. `POST /perc/pin/{off}` saves a policy and `DELETE /perc/pin/{off}` resets it to Auto. `{off}` is the disk offset in bytes. A save or clear is written to the host log as `RAYNU-V-AUDIT: GuestPinSaved` or `GuestPinCleared`. That line is not part of the chained audit export.

### Resource Quotas and FinOps Metering (B18, G5)

**Overview → Resource Metering (FinOps)** lists each guest disk with **Uptime**, **CPU hours**, **RAM**, **GiB-hours**, **Disk I/O**, **Net TX / RX**, and **Throttled**. The card covers host uptime. A stopped disk still shows its totals.

On a guest that is not a template and is not cloning, press **Quotas**. The drawer fields are:

| Field | Range | 0 or empty |
|-------|-------|------------|
| **CPU cap %** (`cpu_pct`) | `10`–`100` | unlimited |
| **Disk IOPS** (`disk_iops`) | `10`–`100000` | unlimited |
| **Disk MiB/s** (`disk_mbps`) | `1`–`2000` | unlimited |
| **Network Mbps** (`net_mbps`) | `1`–`10000` | unlimited |
| **RAM cap MiB** (`ram_cap_mib`) | `2048`–`16384` | unlimited |

**Save** stores the limits. A running guest takes them at once. **Clear All** removes every limit. Up to 16 quota rows are stored on the PERC virtual disk, one per datastore disk. A disk with no saved row is unlimited.

If the guest's RAM is above `ram_cap_mib`, **Start** is refused with `409 ram_cap`. Lower the RAM or raise the cap first.

`GET /perc/metering` returns the meters. `POST /perc/quota/{off}` replaces every limit and applies them at once when the disk is running. `DELETE /perc/quota/{off}` clears them. `{off}` is the disk offset in bytes. A save or clear is written to the host log as `RAYNU-V-AUDIT: GuestQuotaSaved` or `GuestQuotaCleared`. That line is not part of the chained audit export.

### Snapshots and Revert (B16, C13)

On a guest that is not a template and is not cloning, press **Snapshots**. The drawer is titled **Snapshots · guest** and its number. The host keeps up to 8 snapshots in total, stored in hidden datastore extents, and runs one snapshot job at a time.

Type a name of 1 to 12 letters, digits, dots, dashes, or underscores, then press **Take Snapshot**.

| Guest | What you can take |
|-------|-------------------|
| Stopped | A disk-only snapshot. Leave **Include live memory (pauses briefly)** unchecked. |
| Running or paused | A live snapshot of disk and memory. The guest pauses while its state is saved, then resumes on its own if it was running. A guest that was paused stays paused. |

A stopped guest cannot take a live snapshot, and a running guest cannot take a disk-only one.

Each row shows the name, **Disk only** or **Disk + RAM**, the size, and when it was taken. **Revert** returns the guest to that moment. A running guest can revert only to a snapshot that includes memory. For a stopped guest with a memory snapshot, the button reads **Revert disk** and restores only the disk. A live revert needs the guest to have the same memory, vCPU count, and devices as when the snapshot was taken. **Delete** removes a snapshot. While a job runs, the drawer shows its progress. **Cancel** stops a snapshot, or a revert that has not started writing the disk. Once a revert begins overwriting the disk, it cannot be canceled.

While a job runs on a disk, changes to that disk are refused with `409 snapshotting`: Start, Stop, Pause, Resume, the vCPU count, boot-next, the vNIC, pin and quota saves, and the cloud-init seed. A disk that has snapshots cannot be deleted, grown, or made a template until they are deleted.

`GET /perc/snapshots` lists snapshots and the current job. `GET /perc/snapshot/status` reports the job. `POST /perc/snapshot/cancel` cancels it. `POST /perc/disks/{off}/snapshots` takes a snapshot from a JSON body with `name` and optional `memory`. `POST /perc/snapshots/{id}/revert` reverts, with optional `disk_only`. `DELETE /perc/snapshots/{id}` deletes one. `{off}` is the disk offset in bytes. Each create, revert, and delete is written to the host log as `RAYNU-V-AUDIT: GuestSnapshotCreated`, `GuestSnapshotReverted`, or `GuestSnapshotDeleted`. That line is not part of the chained audit export.

### Linux guests

Verified on the lab R640 (`B14`, and Ubuntu before it):

| Distribution | RAM used on the lab | Notes |
|--------------|---------------------|-------|
| Ubuntu 26.04 LTS | `2048` MiB | Live-server ISO. Unattended install is below. |
| openSUSE Leap 15.6 | `2048` MiB | Installed, then cold-booted from disk. |
| Debian GNU/Linux 13 (trixie) | `2048` MiB | Installed, then cold-booted from disk. |
| Rocky Linux 9.9 (Blue Onyx) | `4096` MiB | The minimal installer needs `4096` MiB. |

Set **RAM MiB** and **CPU** on the create form. You can still change vCPUs on the guest row while the guest is stopped.

**Create guest** boots the installer before you can save a vNIC. When the installer needs the network, [carve the disk first](#install-with-the-network-attached), or attach the vNIC after the install and restart the guest.

### Ubuntu 26.04 LTS

Use the Ubuntu live-server ISO. The lab install used `2048` MiB of RAM.

For an unattended Subiquity install (`B12`):

1. Open **+ Create Guest**, keep **Linux ISO**, and set **Disk MiB**. The lab used `12288`.
2. Open **Seed** and fill in **Host**, **User**, and **SSH Key** (a public key such as `ssh-ed25519 AAAA…`). Leave **Seed** on `autoinstall`.
3. Press **Create guest**.

RayNu-V attaches a read-only 64 KiB `CIDATA` device at PCI `00:04.0`. The installer runs without input and reboots into the installed system. The user signs in by SSH key only and has passwordless `sudo`. Because the password is locked, save a vNIC and restart the guest to reach it.

All three fields are required. The hostname takes letters, digits, and hyphens. The username starts with a lowercase letter and cannot be `root`. After the install, stop the guest and press **Clear seed** to remove the device. The user and key stay in the guest.

`systemd-networkd` in Ubuntu applies a saved vNIC address automatically. See [Networking](#networking).

To install the guest agent (`B11`), copy `tools/guest-agent/raynu-guest-agent.py` and `tools/guest-agent/raynu-guest-agent.service` from the RayNu repository into the guest, then run:

```bash
sudo install -m 0755 raynu-guest-agent.py /usr/local/sbin/raynu-guest-agent.py
sudo install -m 0644 raynu-guest-agent.service /etc/systemd/system/raynu-guest-agent.service
sudo systemctl daemon-reload
sudo systemctl enable --now raynu-guest-agent.service
```

The agent needs only Python 3 and talks to the host over `/dev/ttyS1`.

### Windows Server 2022

Windows Server 2022 (`B13`) installs from unmodified media. It gets a virtual NVMe disk and an Intel e1000e network adapter, both driven by drivers that ship with Windows. The `00:04.0` seed device is hidden automatically.

Give a Windows guest at least this much, which is the sizing verified on the lab R640:

| Resource | Minimum |
|----------|---------|
| RAM | `4096` MiB |
| vCPUs | `2` |
| Disk | `40960` MiB |

1. Stage the Windows Server 2022 ISO.
2. Open **+ Create Guest** and choose `windows_iso`. The form raises RAM to `4096` and disk to `40960`. Check that **CPU** is `2` or more.
3. Press **Create guest** and finish setup in **Console & Activity**.

The hypervisor accepts smaller values, so check the three fields yourself. Create Windows guests from this form. A disk made with **Carve disk** has no Windows profile.

To install the guest agent, copy `tools/guest-agent/raynu-guest-agent.ps1` to `C:\raynu-guest-agent.ps1` and register it as a startup task from an elevated PowerShell:

```powershell
$action = New-ScheduledTaskAction -Execute "powershell.exe" `
  -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\raynu-guest-agent.ps1"
$trigger = New-ScheduledTaskTrigger -AtStartup
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero)
Register-ScheduledTask -TaskName RayNuGuestAgent -Action $action -Trigger $trigger `
  -Settings $settings -User "SYSTEM" -RunLevel Highest
Start-ScheduledTask -TaskName RayNuGuestAgent
```

The agent uses the inbox serial driver on `COM2`.

### Networking

A new guest has no network adapter. Press **vNIC** on the guest row, fill in the form, and press **Save**. The adapter appears on the next Start, so restart a running guest. **Detach** removes it. The saved adapter and its MAC survive host reboots.

Both modes need an IP address. **Get from DHCP** asks your LAN for an offer and fills in the fields. You still press **Save**.

RayNu-V passes the saved IP, gateway, and DNS to the guest as a systemd credential in SMBIOS Type 11. This applies in both **Manual** and **DHCP** mode.

| Guest | How it gets its address |
|-------|-------------------------|
| Ubuntu and other `systemd-networkd` guests | Applied automatically at boot from the saved vNIC fields. |
| Windows and guests without `systemd-networkd` | The saved fields are ignored. The guest takes a lease from your LAN DHCP server, or you set a static address inside the guest. |

### Install with the network attached

**Create guest** boots the installer before you can save a vNIC. When a Linux installer needs the network, prepare the disk first:

1. **Datastore → Carve disk** with the size you want.
2. **Guests → vNIC** on the new row, then **Save**. Set vCPUs here too if you need more than one.
3. **Datastore → Install ISO** on the same disk.

For Windows, create the guest from the form, stop it, save the vNIC, and then press **Install ISO** on that disk.

## Golden Images, Templates, and Cloning

`B15` turns a prepared disk into a locked template and copies it into new guests.

### Golden image pipeline

1. Build one guest and apply your hardening baseline, such as a CIS benchmark. Verify it once.
2. Install `cloud-init` and the [guest agent](#ubuntu-2604-lts).
3. Reset machine identity so each clone accepts a new seed, then shut the guest down.
4. Press **Clear boot-next** if it is set, then press **Template**.
5. Press **Clone** for each new guest.

```bash
sudo cloud-init clean --logs --machine-id
sudo poweroff
```

RayNu-V locks the source disk and makes exact copies. You choose and apply the hardening baseline.

### What Template locks

**Template** works on a stopped datastore disk. The row shows `TEMPLATE`, and the flag survives host reboots. These controls stay locked until you press **Untemplate**:

- **Start**
- **Install ISO**, **Grow**, and **Delete**
- vCPU selector
- **Boot next**
- Seed changes, including **Clear seed**

### Clone a guest

1. Stop the source guest. Any stopped datastore disk can be cloned, with or without the template flag.
2. For a Linux clone with its own identity, open **+ Create Guest → Seed** and fill in **Host**, **User**, and **SSH Key**. Do not press **Create guest**. Leave the fields empty for a plain copy.
3. Press **Clone** on the source row.
4. When the clone finishes, save a vNIC on the new row and press **Start**.

| Copied or added | Not copied |
|-----------------|------------|
| Every disk block, at the same size | vNIC and its MAC |
| Saved CPU/RAM profile | Autostart (**Boot next**) |
| A new `cloud` mode `CIDATA` seed (`SeedMode::Cloud`), if you filled one in | UEFI NVRAM |
| | The template flag and the source's own seed |

A clone always uses `cloud` mode. The API refuses an `autoinstall` seed for a clone, and Windows clones take no seed. Clear the seed fields before you press **Create guest** later, or that guest gets the same seed.

### Speed and cancel

One clone runs at a time, in the background. The Guests page shows progress, and both disks show `CLONING`. The copy moves data in 64 KiB chunks. While other guests run, it is paced to one step per tick so live guests stay responsive. When no guest is running, it runs faster, at up to 16 steps per tick.

**Cancel** stops the copy and deletes the partial disk with its profile and seed. The source is untouched. A failed copy rolls back the same way.

### Verified scope

- The lab cloned an Ubuntu 26.04 disk and confirmed the new seed on the clone. That source had not been cleaned with `cloud-init`, so the clone kept the old hostname.
- Cloning Windows guests has been covered by host tests only.

## Console, Serial, Host Log, and Audit

### Display & Serial

Open **Console & Activity → Display & Serial**.

- The selector picks a running slot, `Guest 0` to `Guest 3`. Each Start takes the lowest free slot, so slot numbers differ from the guest numbers on **Guests**. **Console owner** follows the guest that holds the default console, normally the first one started.
- **Connect display** shows the live 1024×768 VGA framebuffer. **Pause display** stops refreshing it.
- **Fullscreen** opens the framebuffer full screen. A floating top hover bar shows the active guest as `Console owner` or `Slot N · #<id> <name>`, with **Ctrl+Alt+Del**, **Esc**, **Tab**, **Enter**, and **Exit**.
- Click the display to capture the mouse and type on the PS/2 keyboard. Press Esc on your keyboard to release the mouse. Use the **Ctrl+Alt+Del**, **Esc**, and **Tab** buttons to send those keys to the guest.
- The pane below shows the guest serial log. **Refresh guest** reloads it. Type in the box and press **Send** to send a line to guest serial. Serial input ignores the slot selector, so use the display when several guests run.

> The serial input buffer holds 16 bytes, and characters past that in one send are dropped. This shows most in early bootloaders. Keep serial input to short commands, or type on the display.

### Host Log & Audit

Open **Console & Activity → Host Log & Audit**. **Refresh host log** shows the hypervisor log, kept apart from guest output. Individual audit events appear there as `RAYNU-V-AUDIT:` lines.

**Audit JSON** and **Audit CSV** download an inventory of the audit chain: the total event count, counts by category, the chain head `tip_hash`, and `chain_ok`. The chain persists across host reboots.

```json
{
  "report": "iso_event_inventory",
  "schema": "iso_event_inventory/v1",
  "tip_hash": "0xb7d708e442e146f8",
  "total": 141,
  "vmcs": 4,
  "ept_map": 0,
  "ept_unmap": 0,
  "msr_block": 0,
  "lifecycle": 10,
  "other": 127,
  "chain_ok": true
}
```

The host verifies the hash chain before every export. A download with `"chain_ok":true` passed. If verification fails, the host refuses the export and the top bar shows `Audit refused (409)`.

## Metrics and Prometheus (E14)

The host serves Prometheus 0.0.4 text at `GET https://<management-address>:8443/metrics`. The request needs `Authorization: Bearer <token>`. A scraper that should not extend the operator idle timer also sends `X-Raynu-Idle: 1`. Unauthenticated requests return `401`. Methods other than `GET` return `400`.

```yaml
scrape_configs:
  - job_name: raynu
    scheme: https
    metrics_path: /metrics
    bearer_token: <session-or-bringup-token>
    static_configs:
      - targets: ['<management-address>:8443']
```

`raynu host metrics` prints the same exposition. **Console & Activity** shows a compact per-guest table from `GET /perc/metering` and a **Fetch /metrics** preview.

Host series: `raynu_host_uptime_seconds`, `raynu_host_cores_online`, `raynu_host_ram_bytes_total`, `raynu_host_ram_bytes_guests_allocated`, `raynu_host_guests_defined`, `raynu_host_guests_running`, `raynu_host_audit_events_total`, `raynu_host_audit_chain_ok`. When an iDRAC snapshot is present: `raynu_host_power_watts`, `raynu_host_thermal_celsius`, `raynu_storage_vd_bytes`, `raynu_storage_vd_ok`, `raynu_storage_drive_ok`, `raynu_storage_drive_predictive_failure`.

Per-guest series, labeled `guest` and `off`: `raynu_guest_up`, `raynu_guest_vcpus`, `raynu_guest_ram_bytes`, `raynu_guest_uptime_seconds`, `raynu_guest_cpu_run_seconds_total`, `raynu_guest_cpu_throttled_seconds_total`, `raynu_guest_cpu_throttle_events_total`, `raynu_guest_disk_read_bytes_total`, `raynu_guest_disk_write_bytes_total`, `raynu_guest_disk_read_ops_total`, `raynu_guest_disk_write_ops_total`, `raynu_guest_disk_throttled_total`, `raynu_guest_net_tx_bytes_total`, `raynu_guest_net_rx_bytes_total`, `raynu_guest_net_tx_packets_total`, `raynu_guest_net_rx_packets_total`, `raynu_guest_net_throttled_total`.

## Firmware Update, Power, Address, and Certificate

### Update

Open **Configure → Firmware Update**. The update line there is the record, and Overview repeats it. Each A/B slot holds up to 8 MiB (8,388,608 B).

1. Choose the signed EFI. The stick file you boot is `EFI/BOOT/BOOTX64.EFI`.
2. Press **Stage update**. The status line stays on `Staging…` until the upload finishes.
3. Wait until the update line says `durable yes` and `saved`. It says `saving` until the last byte of the image is on the spare. The guest keeps running during that write.
4. Press **Keep this slot** only when the next boot should replace `EFI/BOOT/BOOTX64.EFI` and save the current file as `EFI/BOOT/BOOTX64.OLD`. A staged slot with no Keep does not change the stick.
5. Boot the stick. The first boot copies the new file. The boot after that runs it. The build line changes on that second boot.
6. **Roll back**, when the line says `old saved`, arms the following boot to copy `BOOTX64.OLD` back. Press it only when that is what you want. Before the swap, **Roll back** discards the staged slot.

On 2026-11-07, image `4e327820e039` (CI `42384654720`) went from `pending 0 · durable no · saving` to `pending 0 · durable yes · saved` while Guest 3 stayed running. Keep was not pressed. The stick was already that image.

### Management address

In **Configure → Network & Ports**, **Save address** stores the management address, prefix, gateway, DNS, and hostname. **Use DHCP** returns to DHCP. The change applies on the next boot. The open page stays on its current address.

### Port roles

The same tab chooses which jacks carry management and guest traffic: **Dual (LOM 3 mgmt / LOM 4 guest)**, **Dual Swapped**, or **Single-port** on either jack. **Reset** restores the default. The change applies on the next boot, so plan the cabling before you restart. Details are in [Port Roles](port-roles.md).

### Operator account

In **Configure → Access & TLS**, **Save account** stores the operator name and a password of 8 to 64 characters. A saved account replaces the bring-up login.

### TLS certificate

Paste one certificate into **Certificate PEM** and its PKCS#8 RSA-2048 key into **Key PEM**, then press **Save certificate**. The next connection uses it. The open page keeps the certificate it already has. **Use lab certificate** removes yours. On success the line reads `Certificate: operator` with the size in bytes.

### iDRAC

In **Configure → iDRAC**, enter the iDRAC address and credentials and press **Save iDRAC** to feed the Hardware panel. **Poll now** refreshes it. Pin the iDRAC certificate SHA-256. **Persist** stores the password unencrypted on the datastore, and **Clear** erases it.

### Host power

Both actions are under **Host Actions ▾** in the top bar and ask you to confirm. Shut guests down first.

- **Power off host** turns the chassis off.
- **Panic dump** writes a diagnostic dump to the serial console and reboots the host.

After a power loss or restart, the guest saved with **Boot next** starts on its own once RayNu-V boots again.

## Operator CLI (`raynu`)

`raynu` (`E13`) is a command-line client for the same REST API the browser page uses. It runs on your own macOS or Linux machine. The hypervisor host stays shell-less, and `raynu` is not part of the hypervisor image.

### Build the CLI

From a checkout of `main` in the RayNu repository, with Rust installed:

```bash
cargo build --release -p raynu-cli
./target/release/raynu --version
```

Put `target/release/raynu` on your `PATH`. `raynu --help` lists every command, and `raynu <command> --help` describes one.

### Trust the host and sign in

`raynu` verifies the host certificate on every HTTPS connection. It refuses a certificate it does not trust, exits with code `4`, and prints the SHA-256 fingerprint the host presented. Choose one way to trust the host:

- `--pin-sha256 <fingerprint>` accepts only the certificate with that SHA-256. Compare the fingerprint with one you got another way before you pin it. For a certificate you saved under [TLS certificate](#tls-certificate), run `openssl x509 -in cert.pem -noout -fingerprint -sha256`.
- `--cacert <file>` trusts a CA or host certificate file. The certificate must cover the address or name in `--host`.

```bash
raynu login --host https://10.99.99.201:8443 --pin-sha256 <fingerprint>
```

Include `:8443` in the URL. `raynu` reads the operator name from the host, or takes it from `--user`, and asks for the password at a hidden prompt. In a script, pipe the password in with `--password-stdin`. Interactive TOTP sign-in is currently browser and REST API only; `raynu login` sends the username and password only, with no TOTP prompt or flag.

Login saves the host, the trust setting, and the session token in `~/.config/raynu/config.toml`, readable only by you (mode `0600`). Later commands reuse them. With `--json`, login prints the token as `"token":"<redacted>"`.

> The host keeps up to 8 concurrent operator sessions (`E10`). Signing in with `raynu` opens another session beside an open browser tab. `raynu logout` revokes that CLI session on the host with `POST /auth/logout` and then removes the saved token from your config file.

### Core commands

| Command | What it does |
|---------|--------------|
| `raynu host overview` | Shows guests, build, clock, address, port roles, and update state in one reply. |
| `raynu host metrics` | Prints Prometheus host and guest metrics from `GET /metrics`. |
| `raynu guest list` | Lists guests. |
| `raynu disk list` | Lists datastore disks. |
| `raynu disk export <off> --out <file> [--format raw\|qcow2\|vmdk]` | Exports a stopped guest disk or template to an image file. `raw` is the default; `qcow2` and `vmdk` are written sparse. The reply reports the raw SHA-256 of the disk contents. |
| `raynu disk import <file> [--off <disk>] [--format auto\|raw\|qcow2\|vmdk] [--name <display_name>] [--yes]` | Imports a `raw`, `qcow2`, or `VMDK` image onto a guest disk. Without `--off` it carves a new disk sized to the image; `--name` sets the guest display name. `--format auto` detects the image type. |
| `raynu iso upload <file> [--resume\|--force]` | Uploads an ISO to the [ISO Library](#iso-library) and checks that the SHA-256 on the host matches your file. |
| `raynu audit export` | Exports the audit chain inventory. `--format json` is the default, `--format csv` gives CSV, and `--out <file>` writes a file. |
| `raynu logs host\|guest [--follow]` | Shows the host log or a guest serial log. `logs guest <slot>` picks a slot. `--follow` keeps printing new output. |
| `raynu api <method> <path>` | Sends a raw `GET`, `POST`, or `DELETE` request, such as `raynu api GET /host/clock`. |
| `raynu logout` | Revokes the session on the host with `POST /auth/logout`, then removes the saved session token from your config file. |

Add `--json` to any command for machine-readable output.

An interrupted ISO upload continues where it stopped when you upload the same file again. `--resume` continues a partial upload of the same size even when the name differs. `--force` clears the ISO in the library first, without asking. Uploading the ISO that is already stored changes nothing.

### Destructive commands

These commands ask `[y/N]` before they run:

- `host poweroff` and `host panic`
- `disk install <off>`, `disk delete <off>`, and `guest boot reinstall`
- `disk import <file> --off <off>` (overwriting an existing disk asks `[y/N]` and exits `2` in non-interactive mode without `--yes`)
- `vd attach <id> --force`
- `iso clear`, `host addr clear`, `host cert clear`, and `host idrac clear`

`<off>` is the disk offset in bytes, shown in the `OFF` column of `disk list` and `guest list`. Pass `--yes` to skip the prompt. Without a terminal, as in a script, these commands refuse to run and exit with code `2` unless you pass `--yes`.

Raw `raynu api` requests and other commands, such as `guest stop` and `host update confirm`, run without a prompt.

### Verified scope of the CLI

- The lab verified `host update upload` (firmware upload over one connection, with retry after a dropped connection) and `--cacert` verification in loopback TLS tests against the hypervisor's request handlers. The live R640 session did not overwrite firmware.
- PR #541 verified live R640 `host update upload` of an image larger than 4 MiB, then rollback, over TLS, without overwriting `BOOTX64.EFI`.
- The live R640 session used the macOS build of `raynu 0.1.0`. Linux builds are covered by CI and host tests.
- `raynu logout` server-side revocation is covered by loopback E2E tests (`raynu_cli/tests/e2e.rs`). The live E10 session revoked tokens with HTTPS `POST /auth/logout`.
- PR #549 (`C14`) verified a live R640 round-trip with the macOS build of `raynu` from `a4789b28` against `https://10.99.99.201:8443` using `--insecure`: a 64 MiB synthetic sparse `raw` image imported with auto-carve, exported as `raw`, sparse `qcow2`, and sparse `vmdk` with the same raw SHA-256 each time, then re-imported from `qcow2` and `vmdk` with `--yes` and exported again unchanged. The session also confirmed the `409 running`, `409 template`, `404 nodisk`, `401 unauthorized`, and `400 badrange` refusals and the non-TTY `rc=2` without `--yes`. It did not boot an imported OS image or run an external `qemu-img check` on the exported files. Paused/cloning/snapshotting refusals, keep-alive body slicing and retry, QCOW2 backing-file and oversized-L1 rejection, VMDK multi-extent/delta/footer rejection, and hosted descriptor+flat VMDK import are covered by unit and E2E tests (`mgmt/disk_xfer_test.rs`, `raynu_cli/`), not by live iron.

## Operational Limits

| Limit | Value |
|-------|-------|
| Concurrent running guests | `4` |
| PERC datastore disks | `16`, shared with hidden system extents, such as the one used for an ISO near 4 GiB or larger |
| Saved custom CPU/RAM profiles | `8`. Each Windows guest uses one. A Linux guest uses one when RAM is not `2048` MiB or the CPU count is not `1`. |
| Saved autostart entries | `8`. The first entry starts at boot. |
| Saved vNICs | `8`, one per guest |
| Saved cloud-init seeds | `16` |
| Saved CPU pin policies | `16`, one per datastore disk |
| Saved quota policies | `16`, one per datastore disk |
| Saved custom guest display names | `16`, one per datastore disk (`1`-`22` printable ASCII characters; quotes, backslash, backtick, `<`, `>`, `&`, and leading/trailing spaces refused). |
| Embedded RayNu Tools ISO | Read-only in-firmware ISO with the Linux and Windows guest-agent installers. Armed per disk, up to `16` disks. |
| Staged ISOs in the library | `1` |
| Concurrent clone jobs | `1` |
| Thin pool | `1` per attached VD, `64`–`65536` MiB, allocated in `1 MiB` slabs after a `1 MiB` A/B metadata header |
| Thin disks | Up to `16`, `64`–`65536` MiB virtual size each. Together they may overcommit the pool's capacity. |
| Scheduled backup (C15) | `1` target per host; interval `0` (manual-only) or `15`–`10080` minutes; path and token up to `96` bytes each; plaintext HTTP PUT over LOM 3; tail thick disks only; `1` concurrent backup job. |
| NFSv3 datastore (C19) | `1` configured export per host; export path up to `96` bytes; filenames up to `64` bytes; up to `32` directory entries listed per refresh; `8 KiB` NFSv3 RPC read/write slice (`4 KiB` direct REST `files/rw` cap); `1` concurrent NFS operation (`30 s` stall timeout); privileged local TCP source ports `700`–`955`. |
| iSCSI SAN (MPIO) (C18) | `1` configured target per host (IQN up to `96` bytes, initiator IQN up to `64` bytes, CHAP user/secret up to `48` bytes each); up to `2` MPIO portals (`failover` or `round_robin`); `LUN 0`–`16383`; up to `16` discovered portals; `8 KiB` SCSI transfer slice (`4 KiB` direct REST `/perc/iscsi/rw` cap); `15 s` stall timeout; local TCP ports `61440`–`65533`. |
| Snapshots, host-wide | `8` |
| Concurrent snapshot jobs | `1` |
| Guest RAM | `2048`–`16384` MiB in even steps. The Linux default is `2048` MiB. The Windows form starts at `4096` MiB. |
| Guest vCPUs | `1`–`4` per guest, and no more than the host cores online. The lab R640 has 16 cores, so the limit there is `4`. |
