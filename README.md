<p align="center">
  <img src="docs/assets/logo.svg" alt="Nidal logo: a nest with three eggs" width="160">
</p>

# Nidal

Lightweight virtualization platform written in Rust to run KVM virtual machines on Linux servers, from a single-node homelab to a small cluster. One binary, a web UI, a REST API and a CLI. No Node.js, no database server and no extra runtime on the host.

*[Leer en español](README.es.md) · Website: [dms2350.github.io/Nidal](https://dms2350.github.io/Nidal/)*

> **Status: experimental (v0.36.0).** One or several nodes, with web UI, API and CLI, installable from its own ISO. Not meant for production yet.

**Try it in about 10 minutes:** download the ISO from the [latest release](https://github.com/dms2350/Nidal/releases/latest), boot a spare machine or a VM with nested virtualization from it, answer a few questions and open `https://<ip>:8443`. Details in [Install from the ISO](#install-from-the-iso).

<p align="center">
  <img src="docs/assets/screenshots/dashboard.jpg" alt="Nidal dashboard: top bar, resource tree with nodes, VMs, networks and stores, the datacenter menu, node CPU, memory, disk and VM counts with live charts, and recent tasks" width="800">
</p>
<p align="center">
  <img src="docs/assets/screenshots/vm-list.jpg" alt="Virtual machine list with state, IP, vCPU, RAM, image and CPU usage" width="395">
  <img src="docs/assets/screenshots/vm-detail.jpg" alt="Virtual machine detail with its network, image, resources and live CPU and memory charts" width="395">
</p>
<p align="center">
  <img src="docs/assets/screenshots/console.jpg" alt="Graphical console in the browser showing a Debian VM, with the resource tree and recent tasks" width="800">
</p>

The web UI is in English and Spanish (it follows the browser language; switch it from the top bar), with light and dark mode.

## Where Nidal is going

Nidal aims to be a complete virtualization platform. It gets there step by step, on a lighter and modern foundation: one Rust binary, an API-first design and a small codebase anyone can read. Each release adds a piece and ships with its own installer ISO, tested end to end.

| | Nidal today | Nidal next ([roadmap](#roadmap)) |
|---|---|---|
| Virtual machines | KVM with web UI, API, CLI, consoles, live resources, snapshots of the whole VM (disks, UEFI variables and TPM), several disks and NICs per VM (added, removed and moved to another network live), a fixed IP you can change, a choice of CPU model, a virtual TPM and Secure Boot, storage migration, templates, full (also of a running VM) and linked clones, and import from VMware (OVA/VMDK) | — |
| Storage | qcow2 files, on the local disk or NFS | LVM-thin, then more backends |
| Networking | Internal networks with NAT and DHCP (isolated from each other), bridge to the LAN, VLAN networks, an inbound and outbound firewall per VM and datacenter-wide rules | — |
| Backups | Live (all the disks at the same instant, with the guest frozen if it has the Guest Agent, along with the UEFI variables and the TPM) and scheduled backups with retention, full or incremental, checking that a backup is not damaged (also on a schedule), restore over the VM or as a new one, backup to image, off-host NFS stores | S3 targets |
| Users | Users and groups with built-in or custom roles and fine-grained privileges (node-wide or per VM), API tokens and datacenter quotas | Several projects and external sign-in (LDAP) |
| Scale | Several nodes from one control, cold migration, live migration and high availability of VMs with disks on NFS, with watchdog fencing | Other shared storage (Ceph, iSCSI) |

**Built with:** Rust (`tokio`, `axum`, `sqlx`, `rustls` with post-quantum key exchange), SQLite, QEMU/KVM driven over QMP as systemd units, Linux bridges with `nftables` and `dnsmasq`, `cloud-init`, and a SvelteKit + Tailwind web UI (xterm.js, noVNC) embedded in the binary.

## Install from the ISO

The ISO installs a minimal Debian 13 with Nidal ready to use, without network access during the install.

- **Requirements:** x86_64 with VT-x/AMD-V, 2 GiB of RAM to install (4 GiB or more to run VMs), a disk of at least 16 GiB. UEFI (with or without Secure Boot) or BIOS.
- **Tested** on QEMU (UEFI with Secure Boot and BIOS) and Hyper-V Gen2 with Secure Boot. Real hardware and VirtualBox are not tested yet. In a VM, enable nested virtualization so Nidal can run VMs inside it.
- **Secure Boot** uses Debian's signed shim. If the firmware only trusts Microsoft's own key, enable the "third-party UEFI CA" option or turn Secure Boot off.

1. Download `nidal-<version>-amd64.iso` and `SHA256SUMS` from the [releases](https://github.com/dms2350/Nidal/releases) and verify them:
   ```bash
   sha256sum -c SHA256SUMS --ignore-missing
   gh attestation verify nidal-*-amd64.iso -R dms2350/Nidal   # optional: proves it was built by this repo's CI
   ```
2. Write it to a USB stick as a raw image: `sudo dd if=nidal-<version>-amd64.iso of=/dev/sdX bs=4M conv=fsync`, or Rufus in **DD mode**, or balenaEtcher. In a VM, attach it as a CD/DVD.
3. Boot from it. The installer asks for the keyboard, the target disk, the network (DHCP or static), the host name, the time zone and one password (12 characters or more) for `root` and for the web user `admin`, plus an optional SSH key.
4. **The whole target disk is erased**: you confirm by typing its name. Nothing else is touched.
5. When it finishes, remove the USB or DVD and reboot. The console shows `https://<ip>:8443`.

The installed system:
- opens only ports 22 (SSH, keys only: password login is disabled) and 8443 (Nidal). To open another one, add it to `tcp dport` in `/etc/nftables.conf` and run `systemctl reload nftables`;
- installs Debian security updates automatically but never reboots on its own: a new kernel needs a `reboot`;
- upgrades Nidal with the `.deb` of a newer release (`apt install ./nidal_*.deb`); VMs keep running.


**Testing on Hyper-V with the `lan` network:** Hyper-V drops traffic from MACs that don't belong to the VM, so bridged VMs get no network until you turn on MAC spoofing for the Nidal VM (with it stopped, in an admin PowerShell): `Set-VMNetworkAdapter -VMName nidal-iso -MacAddressSpoofing On`. On VirtualBox, use a bridged adapter with *Promiscuous mode: Allow all*.

**Unattended install:** create a small volume (USB stick or second CD) labelled `NIDAL-AUTO` containing `nidal-answers.toml`, and boot the ISO with it attached. The installer counts down 10 s (Esc cancels) and installs without questions. If the file is invalid it erases nothing and opens the normal installer showing the error.

```toml
disk = "/dev/disk/by-id/nvme-EXAMPLE"   # whole disk to erase
wipe = true                             # required
hostname = "nidal1.lan"
timezone = "Europe/Madrid"
keyboard = "es"
password = "at-least-12-characters"
ssh_authorized_keys = ["ssh-ed25519 AAAA... you@laptop"]
after = "reboot"                        # or "poweroff"

[network]
interface = "auto"
mode = "dhcp"            # or "static" with address = "192.168.1.10/24", gateway and dns = ["192.168.1.1"]
```

## Install on an existing Debian 13 / Ubuntu 24.04

Download the latest `nidal_*_amd64.deb` from the [releases](https://github.com/dms2350/Nidal/releases) or from the CI artifacts, then:

```bash
sudo apt install ./nidal_0.36.0-1_amd64.deb      # pulls QEMU, OVMF, xorriso, nftables...
sudo journalctl -u nidal-server | grep -i contraseña   # initial admin password (shown once)
```

Open `https://<server-ip>:8443` and sign in as `admin`. The certificate is issued by a local CA, so the browser warns once: accept the exception, or import `/var/lib/nidal/tls/ca.pem`. The certificate already covers the host name and its global IPv4 addresses; add more names in `/etc/default/nidal` (`NIDAL_TLS_SAN=`) and restart the service.

CLI, as a normal user (`ca.pem` is world-readable, the rest of `/var/lib/nidal` is not):

```bash
nidal login --server https://localhost:8443 --ca-cert /var/lib/nidal/tls/ca.pem
nidal vm create --image debian-13 --cpu 2 --ram 2048 --name web
nidal vm list
```

Cloud images: `sudo bash scripts/fetch-image.sh /var/lib/nidal` downloads and verifies Debian 13. You can also upload an ISO from the web UI and install from it.

- Configuration: `/etc/default/nidal` (listen address, DNS for VMs, TLS names, initial password).
- `apt remove nidal` stops the service; VMs and `/var/lib/nidal` are kept. Upgrading the package does not restart running VMs, and the database is backed up to `/var/lib/nidal/backups/` before any migration.

## What it does

- Creates, starts, stops, pauses and deletes VMs with **QEMU/KVM**. Each VM is a systemd unit and **survives restarts of the Nidal server**.
- **Web UI** embedded in the binary: dashboard with live charts (CPU, memory, disk and network, last hour), VM list and detail, creation wizard, images and ISOs, task history, disks and networks.
- **Consoles in the browser**: serial (xterm.js) and graphical (noVNC), proxied through the authenticated API (the VNC port is never exposed).
- **Cloud images** (qcow2 copy-on-write + cloud-init: user, SSH keys, hostname, static IP) or **installation from ISO** with a blank disk, hot-swappable CD-ROMs and an optional second CD.
- **ISOs**: upload from the browser with progress, or download by URL as a background task with optional SHA-256 and SSRF protection.
- Save a stopped VM's disk as a reusable image.
- **Network** with two modes you can mix:
  - `default`: internal 10.77.0.0/24 network with NAT. Nidal gives each VM its IP over DHCP (always the same, reserved by MAC), so a VM installed from an ISO needs no network setup; Docker's `FORWARD DROP` is detected and handled.
  - `lan` (bridge): the VM joins your physical network like any other machine and gets its IP from the router. It shows up by itself when the host has a `br0` bridge (the ISO creates it at install time). On a hand-installed Debian, create `br0` with the physical interface in it and restart `nidal-server`; another name is set with `NIDAL_LAN_BRIDGE`. Optionally give the VM a fixed IP when creating it (`--ip 192.168.1.50/24 --gateway 192.168.1.1`), which can be changed or removed later in the Hardware tab: cloud images get it through cloud-init, and for an ISO the panel shows what to type in the installer. Without one, the panel shows the IP the VM is seen using on the network (learned from its ARP traffic) and its MAC, for a DHCP reservation on the router.
- **Live resources**: while a VM runs you can add vCPUs, RAM (in 128 MiB blocks) and space on its disks, attach or remove data disks (virtio bus) and NICs, and move a NIC to another network, without restarting it; the guest brings the new CPU and RAM online (Windows and most current Linux do it by themselves). Shrinking CPU or RAM while it runs is saved as a pending change and applied at the next start. VMs started with a version older than 0.2.5 need one stop and start.
- **About** page with the installed version; a newer release on GitHub is flagged in red and installed with one button (the `.deb` is checked against the release `SHA256SUMS`; progress in `journalctl -u nidal-upgrade`). `NIDAL_UPDATE_CHECK=false` turns the check off.
- **Notifications**: with `NIDAL_NOTIFY_WEBHOOK` set, every failed task (download, import, backup...) is sent as a JSON POST to that URL; its `text` field works as-is with chat webhooks such as Slack or Mattermost.
- REST API with OpenAPI (`/api/openapi.json`), HTTPS only, session cookie or revocable API tokens; `Origin` checked on cookie sessions.
- **Users and permissions**: roles with fine-grained privileges (VM.PowerMgmt, VM.Console, VM.Config…) node-wide or per VM; each user only sees what they have rights on.
- Post-quantum TLS: hybrid X25519 + ML-KEM-768 key exchange is preferred (with classic fallback for old clients), protecting recorded traffic against future quantum decryption.
- Reconciliation at start and every 30 s between the database and what really runs on the host.

### Windows guests

Create the VM from the Windows ISO and attach `virtio-win*.iso` as the second CD (the wizard suggests it). During setup choose *Load driver* and pick `viostor` from the virtio-win CD to see the disk; install `NetKVM` (network) afterwards. The network configures itself over DHCP; NetKVM is needed for Windows to see the card.

## Build from source

```bash
sudo apt install -y qemu-system-x86 qemu-utils ovmf swtpm xorriso nftables build-essential git curl netcat-openbsd jq
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh        # stable Rust, edition 2024
git clone https://github.com/dms2350/Nidal.git && cd Nidal
bash scripts/build-deb.sh                  # builds the UI and the .deb (target/debian/)
# or, without packaging:
(cd web && npm ci && npm run build) && cargo build --release
sudo NIDAL_ADMIN_PASSWORD='change-me' ./target/release/nidal-server --data-dir /var/lib/nidal
```

**Node.js 24 is only needed to build the UI** (`web/`); the resulting static files are embedded in `nidal-server`. `sudo bash scripts/check-env.sh /var/lib/nidal` checks the host. Requirements: Linux x86_64 with KVM and systemd; `nidal-server` runs as root. Tested on Debian 13 and on WSL2 with Ubuntu 24.04.

On WSL, keep `target/` and `node_modules` on the Linux filesystem (ext4): `npm ci` fails with `EPERM` on `/mnt/c`. Node via nvm: `curl -o- https://raw.githubusercontent.com/nvm-sh/nvm/v0.42.0/install.sh | bash && nvm install 24`.

## Development

```bash
cargo fmt --all --check
SQLX_OFFLINE=true cargo clippy --workspace --all-targets -- -D warnings
SQLX_OFFLINE=true cargo test --workspace
(cd web && npm run check && npm test && npm run build)
```

- SQL is checked at compile time with sqlx; after changing a query run `cargo sqlx prepare --workspace -- --all-targets` and commit `.sqlx/`.
- API types for the UI are generated from `web/src/lib/api/openapi.json` (`npm run gen:api`); CI fails if they drift.
- Root/KVM tests are `#[ignore]`d. End-to-end tests start a real server and VMs: `sudo -E MAX_SECS=15 bash tests/e2e-fase1.sh` and `sudo -E bash tests/e2e-fase2.sh`.

| Crate | Contents |
|---|---|
| `nidal-common` | Shared types, input validation, the `NodeApi` trait |
| `nidal-agent` | QEMU/QMP, systemd, disks, cloud-init, network, metrics |
| `nidal-control` | SQLite, auth, REST API, tasks, metrics, reconciliation |
| `nidal-server` | Single binary: control + agent + HTTPS + embedded UI |
| `nidal-cli` | `nidal` CLI |
| `nidal-installer` | Installer of the ISO (TUI and unattended mode) |
| `web/` | SvelteKit UI (compiled to static files) |

Architecture and roadmap (in Spanish): [docs/nidal_arquitectura_y_roadmap.md](docs/nidal_arquitectura_y_roadmap.md). Phase plans: [fase1](docs/fase1-plan.md), [fase2](docs/fase2-plan.md).

## Roadmap

- **Phase 1**: single-node MVP, API and CLI. Done.
- **Phase 2**: web UI, browser consoles, live metrics, ISO install, `.deb`. Done.
- **Installable ISO** (v0.2.1): offline installer, UEFI Secure Boot and BIOS, unattended mode. Done; plan in [docs/iso-plan.md](docs/iso-plan.md). The ISO is built with `scripts/build-iso.sh` (Docker) and tested end to end with `tests/iso-install.sh`.
- **v0.2.2**: edit vCPU, RAM and disk size (grow only) of a stopped VM, ISO upload progress visible from any page, and VM memory reported without the file cache.
- **v0.2.3**: clearer installer: visible cursor in the active field, the cursor jumps to the field with an error, two-line key help, and DNS prefilled with the gateway when DHCP gives none.
- **v0.2.4**: the installed console now uses the keyboard layout chosen in the installer (it always loaded the US layout, so passwords with symbols or ñ failed at the console).
- **v0.2.5**: DHCP on the internal network (VMs installed from an ISO no longer need manual network setup), bridge mode with the `lan` network on `br0` (the installer creates it), vCPUs, RAM and disk growable while the VM runs, About page with a new-version notice, and fixes: the `tun` module is loaded at start, the VM table actions menu, and rounded B/s rates.
- **v0.2.6**: the `lan` network shows each VM's MAC and the IP it is seen using (learned from its ARP traffic), and a VM on `lan` can get a fixed IP when created (cloud-init for cloud images; for an ISO the panel shows what to type in the installer). The README gets screenshots.
- **v0.2.7**: upgrade Nidal from the web UI: the About page has an *Upgrade* button that downloads the release `.deb`, checks it against `SHA256SUMS` and installs it with apt (VMs keep running). New versions are checked every hour instead of every 6.
- **v0.2.8**: richer VM page and a left sidebar (hamburger menu on mobile): uptime, the IPs the guest reports through the QEMU Guest Agent, notes and tags, start at host boot with a boot order, and a per-VM history of actions (who, when, result).
- **v0.3.0**: snapshots (live or with the VM off; revert with it off) and import from VMware and other hypervisors: upload an OVA, VMDK, VHDX, VHD, qcow2 or raw disk and it becomes an image (disks that point to other host files are refused). VMs can use a SATA disk and an Intel e1000 NIC for guests without virtio drivers, and disk images without SSH keys boot without cloud-init.
- **v0.3.1**: backups. Full, compressed copies of a VM's disk in `/var/lib/nidal/backups`, taken without stopping it (QEMU `blockdev-backup`). Back up a VM by hand or with scheduled jobs (days of the week, server time, all VMs or chosen ones, keep the last N). Restore over the VM (stopped), or turn a backup into an image to bring up a new VM, even when the original was deleted. New Backups page and a section in each VM.
- **v0.3.2**: inbound firewall per VM. Ordered rules (allow or block; TCP, UDP, ping or all; port or range; IPv4 source network) and, when it is on, everything else is dropped; replies to what the VM opens always get back. Applied with nftables on the bridge (`bridge nidal_fw` table), so it works the same on the NAT network and on the bridge to the LAN, and it is in place before VMs start when the host boots.
- **v0.3.3**: several NICs and disks per VM. Up to 7 NICs besides the main one, each on its own network (NAT or LAN) and model (virtio or e1000); on the NAT network they get a reserved DHCP address, the firewall covers all of them and metrics add up their traffic. Up to 3 empty data disks besides the system disk, on the same bus (virtio or SATA); they are independent and left out of snapshots and backups. Both are added and removed with the VM stopped.
- **v0.3.4**: users and role-based permissions. Fine-grained privileges (VM.PowerMgmt, VM.Console, VM.Config, VM.Snapshot, VM.Backup, Datastore.Allocate, Sys.Audit and more) grouped in fixed roles (Administrator, VMAdmin, VMUser, Auditor, DatastoreAdmin), each granted node-wide or for a single VM. A user only sees the VMs they have rights on, and the menu and buttons follow their privileges. New Users page (create, delete, reset password, grant roles) and My account to change your own password; existing users stay administrators. Also Intel e1000e and VMware vmxnet3 NICs (the driver VMs imported from ESXi already have).
- **v0.3.5**: safer disks and VMs. Every disk passes TRIM/discard through (space the guest frees goes back to the host) and each virtio disk gets its own I/O thread. A VM can be protected against deletion (it cannot be deleted nor lose data disks until the box is unticked). Shrinking CPU or RAM on a running VM is kept as a pending change and applied at the next start, and the VM page shows it. A live backup locks the VM so nothing else touches it halfway. Failed tasks (downloads, imports, backups) can be sent to a webhook with `NIDAL_NOTIFY_WEBHOOK`.
- **v0.4.0**: multi-node. One control manages several hosts: on each extra host, `nidal node join` with a one-time token from the Nodes page, then `nidal-server --agent-only`; the control talks to it over HTTPS with mutual certificates signed by its own CA. When creating a VM you pick the node or let Nidal choose the one with the most free memory that has the image. Images can be copied to another node, a stopped VM can be migrated cold to another node (web, CLI or API), each node keeps its own network, DHCP and firewall, and a node that reboots starts its autostart VMs on its own. No shared storage or live migration yet.
- **v0.4.1**: tree navigation in the web UI. The sidebar shows a resource tree (datacenter, nodes and their VMs with a status dot) and a "Create VM" button; each node has its own page with CPU, memory, disk, VMs and images; the VM page is split into tabs (Summary, Console, Hardware, Options, Firewall, Snapshots, Backups, History, Migrate) with links that can be shared; a bottom panel shows the latest tasks on every page. New Search page (nodes and VMs in one filterable table) and datacenter Notes saved on the server.
- **v0.4.2**: the web UI speaks English and Spanish. It follows the browser language (English unless the browser is in Spanish) and a selector in the sidebar and on the login page switches it and remembers the choice; numbers and dates follow the language too. A sun and moon button switches between light and dark mode on every page, including login; without a choice it follows the system. Error messages that come from the server are still in Spanish.
- **v0.5.0**: off-host backups. Add an NFS share as a backup store (Backups page or `POST /api/backup-stores`) and every node mounts it by itself under `/var/lib/nidal/backup-stores/<name>`; manual and scheduled backups can go there instead of the node's local folder, so they survive losing the host, and a backup on a shared store can be turned into an image on any node to bring the VM back elsewhere. Nidal never writes into an unmounted store, a NAS that does not answer does not hold up the rest, and the package now depends on `nfs-common`.
- **v0.5.1**: each backup remembers the node that made it. Deleting a backup in the local store, turning it into an image or restoring it now goes to that node, even when the VM has moved since; asking for another node is refused with a clear message instead of looking for the file in the wrong place.
- **v0.6.0**: datacenter firewall. A new Firewall page (or `PUT /api/firewall`) holds inbound rules for every VM at once, such as "SSH only from the admin network"; they go before the rules of each VM that has its firewall on, so they win, and they never turn on the firewall of a VM that has it off. Changes are applied on every node right away. The rule editor is the same as on the VM page.
- **v0.7.0**: datacenter quotas. A new Quotas page (or `PUT /api/quota`) caps the vCPUs, RAM and disk that can be allocated across all VMs, running or not, and shows what is allocated next to each limit. Creating a VM, giving it more CPU, RAM or disk, or adding a data disk is refused with a clear message when it would go over; lowering resources or deleting is always allowed, even above the limit.
- **v0.8.0**: VM disks on shared storage and live migration. When creating a VM you can put its disks on an NFS store (the same stores used for backups) instead of the node's local folder. Such a VM moves to another node without copying its disks: switched off, in a cold migration; running, in a live migration from its Migrate tab (or `POST /api/instances/{id}/migrate` with `"online": true`), where only its memory travels and the guest keeps running. Live migration needs the same CPU model on both nodes, because VMs use the host CPU. A store holding VM disks cannot be removed.
- **v0.9.0**: basic high availability. A VM with its disks on an NFS store can be marked HA in its settings (while stopped). The control plane checks every remote node every 10 seconds; if one stops responding for 2 minutes, its HA VMs that should be running start on the online node with the fewest VMs, and the history and task list say so. To make sure the same VM never runs twice, a node that hears nothing from the control plane for one minute powers off its own HA VMs by itself; when it comes back, the control plane tells it to let go of the VMs now running elsewhere. VMs on the control-plane node itself are not protected, because there is only one control plane. The Nodes page shows whether each node is online.
- **v0.10.0**: CPU model per VM. When creating a VM, or later in its settings while it is stopped, you can pick its CPU model: `host` (the default) passes the node CPU through as is and is the fastest; `qemu64`, `Nehalem`, `Haswell-noTSX` or `EPYC` show the guest a generic CPU, so the VM can migrate live between nodes whose CPUs differ (the node needs at least that generation). The API takes it as `cpu` when creating or in `PATCH /api/instances/{id}`.
- **v0.11.1**: a new two-column menu. A top bar holds search, "Create VM", the user, language, light/dark mode and log out. The first column is only the resource tree, full height: datacenter, nodes, their VMs with a status dot, and each node's networks and stores. The second column is the menu of whatever is selected in the tree, with icons: the datacenter (summary, VMs, notes, tasks, nodes, permissions, firewall, networks, storage), a node (summary and its VMs, images, disks, networks and tasks) or a VM (its tabs: summary, console, hardware, options, firewall, snapshots, backups, history, migrate). On mobile both columns sit behind the menu button. New screenshots.
- **v0.12.0**: templates and cloning. In the Options tab of a stopped VM, "Template" marks it as a template: it loses autostart and cannot be started (or `PATCH /api/instances/{id}` with `{"template": true}`; not with HA). "Clone" in the same tab creates a full copy of any stopped VM, template or not, on the same node and store, with a new name (or `POST /api/instances/{id}/clone` with `{"name": ...}`): same CPU, RAM, CPU model, firmware, buses, firewall rules, copied disks and network cards with new MACs (and a new IP on the internal network; a bridged card asks for DHCP). Cloud-init gets a new seed so the guest takes a new identity. Snapshots are not copied. Templates show their own icon in the tree.
- **v0.12.1**: lighter clones with their own identity. A clone now keeps relying on the same base image as its source instead of carrying a full copy of it, so it takes up only what the source VM wrote (about 26 MB instead of 970 MB for a fresh Debian 13) and is ready in under a second instead of 12. Fixed: a clone, or a VM created from an image saved from another VM, kept the `machine-id` of the original; two such VMs on the `lan` network could ask for the same IP by DHCP. New VMs with cloud-init now renew it on their first boot when the disk comes from another VM, and ask DHCP for an address by their MAC. Clones made with v0.12.0 keep the repeated `machine-id`: clone them again, or run `sudo rm /etc/machine-id && sudo systemd-machine-id-setup` inside and reboot.
- **v0.12.2**: clone to another node. A stopped VM with its disks on an NFS store can be cloned straight onto another node: "Clone" in the Options tab lets you pick the target node (or `node` in `POST /api/instances/{id}/clone`). One template on the NAS is now enough to spread VMs over all the nodes without creating them on its own node and migrating them afterwards. The chosen node needs the VM base image and its CDs. With the disks in the node local folder, the clone still starts out on the same node.
- **v0.13.0**: linked clones. When cloning a template, "Linked clone" (or `"linked": true` in `POST /api/instances/{id}/clone`) creates the new VM almost instantly: its disks start out empty and read from the template ones, so it only takes up what it writes. It works in the node local folder and on an NFS store, where the clone can start out on another node. While it has linked clones, a template cannot be deleted, unmarked, resized or restored, and its disks cannot be moved. Moving a clone to another store, or migrating it with local disks, turns it into an independent VM.
- **v0.14.0**: custom roles. In Users, "New role" combines the privileges you pick (for example, only viewing and opening the console, or only snapshots and backups), and the role is assigned like the built-in ones, node-wide or for one VM (or `POST /api/roles` with `{"role": ..., "privileges": [...]}`). Editing it takes effect right away for whoever already has it. An assigned role cannot be deleted until it is removed from its users. Managing users (`User.Modify`) stays exclusive to Administrator, because whoever can do it can take any role.
- **v0.15.0**: user groups. In Users, "New group" brings several people together and gives them the same roles at once, node-wide or for one VM (or `POST /api/groups`, with `PUT /api/groups/{id}/members/{user}` and `POST /api/groups/{id}/grants`). Each member adds the group roles to their own, and loses them as soon as they leave it or the group is deleted. Administrator cannot be given to a group: it is assigned to each person, so that at least one administrator always remains.
- **v0.16.0**: clone a running VM. "Clone", in the Options tab, no longer asks you to shut the VM down (nor does `POST /api/instances/{id}/clone`): it keeps running while QEMU copies all its disks as they were at the same instant. The copy takes up only what the VM wrote on top of its base image, starts out stopped with new MACs and, with the disks on an NFS store, can go to another node. Its disks are as after a power cut, just like hot backups: for a busy database, stop that service while cloning or shut the VM down first. If the VM shuts down halfway, the clone is discarded and the source is left untouched. On several nodes, update the node where the VM runs too.
- **v0.17.0**: consistent copies of running VMs. If the guest has `qemu-guest-agent` installed, Nidal freezes its file systems just while it fixes the instant of a backup, a snapshot or a clone, and thaws them right away: whatever the system had not written yet is saved too. There is nothing to enable; without the agent everything works as before, as after a power cut, and the log of the backup or clone task says which of the two it was. A database may keep data in its own memory: to include it, use the agent `fsfreeze-hook` scripts inside the guest. On several nodes, update the node where the VM runs too.
- **v0.18.0**: backups and snapshots of the whole VM. Until now they only saved the system disk; from this version they include the data disks too, all at the same instant if the VM is running. There is nothing to enable. Each disk of a backup is a file (`<backup>.qcow2` and `<backup>.diskN.qcow2`). Restoring brings back every disk in the backup, even one removed later, and leaves alone those that are not in it: earlier backups and snapshots still work for the system disk and leave the data disks as they are. "To image" asks which disk to use (or `"disk": N` in `POST /api/backups/{id}/image`), so the data of a deleted VM can be rescued. A data disk can no longer be removed while the VM has snapshots: delete them first. Backups will take up more space for VMs with data disks: check the free space and how many you keep. Fixed: backing up a VM whose name is longer than 35 characters failed. On several nodes, update all of them: one with an earlier version refuses backups, restores and snapshots until it is updated.
- **v0.19.0**: growing data disks. Until now only the system disk could grow; in the Hardware tab, each data disk now has "Grow disk" (or `PATCH /api/instances/{id}/disks/{slot}` with `{"size_gb": N}`), with the VM running or shut down. A disk can only grow, and the partition then has to be extended from inside the guest. As with the system disk, it is refused while the VM has snapshots or is a template with linked clones, and the growth counts towards the quota. On several nodes, update all of them: one with an earlier version refuses to grow data disks.
- **v0.20.0**: adding and removing data disks with the VM running. In the Hardware tab (or with `POST` and `DELETE` on `/api/instances/{id}/disks`), a new disk shows up in the guest without a restart. To remove one, unmount it in the guest first: Nidal asks the guest to release it and only then deletes the file; if there is no answer in 20 seconds, nothing is deleted. It needs the virtio bus (with SATA, shut the VM down), and a VM that was already running when you updated needs one stop and start. Disks added with earlier versions stay where they were, so that the names of the guest network cards do not change, and are removed with the VM shut down. On several nodes, update all of them: one with an earlier version refuses live changes, and a VM started with this version cannot be live-migrated to it.
- **v0.21.0**: adding and removing NICs with the VM running. In the Hardware tab (or with `POST` and `DELETE` on `/api/instances/{id}/nics`), a new card of any model shows up in the guest without a restart, with its IP already reserved in the DHCP server on the NAT network; if the guest does not configure it by itself, enable it there. When removing one, Nidal asks the guest to release it; if there is no answer in 20 seconds, the card stays. It keeps its name in the guest after a restart. The main card cannot be removed, and a VM that was already running when you updated needs one stop and start. Cards added with earlier versions stay where they were, so that their names do not change, and are removed with the VM shut down. On several nodes, update all of them: one with an earlier version refuses live changes, and a VM started with this version cannot be live-migrated to it, nor one started with the earlier version to a node already updated.
- **v0.22.0**: moving a NIC to another network, the main one included, with the VM running or shut down. In the Hardware tab, pick the network on the card itself (or `PATCH /api/instances/{id}/nics/{slot}` with `{"network": "lan"}`). The card keeps its MAC and its name in the guest and gets another IP: on the NAT network Nidal reserves a new one, and on `lan` the router gives it (a fixed IP chosen when creating the VM is lost). The guest sees the cable unplugged for a couple of seconds; if it uses DHCP, it takes the new IP by itself. Cloud images carry the IP of the main card in their cloud-init disk, which Nidal updates: restart the VM to apply it (twice if it was created with an earlier version). In other cases with a fixed IP, change it inside the VM. On new cloud VMs, cloud-init writes its network configuration again at every boot: if you change it by hand, use another file, not `50-cloud-init.yaml`. On several nodes, update all of them: one with an earlier version refuses to change the network.
- **v0.23.0**: setting, changing or removing the fixed IP of a VM on `lan` after creating it, running or shut down. In the Hardware tab, type the IP and the gateway, or leave them empty to go back to DHCP (or `PATCH /api/instances/{id}/nics/0` with `{"network": "lan", "ip": "192.168.1.50/24", "gateway": "192.168.1.1"}`). A cloud image applies it when the VM restarts (on the second restart if it was created before v0.22). On a VM installed from an ISO, Nidal only records it: change it inside too. An imported disk without SSH keys has nothing to apply it, so it is refused. It is only for the main card. In the API, sending `{"network": "lan"}` again without `ip` removes the fixed IP; it used to do nothing.
- **v0.24.0**: a virtual TPM 2.0 per VM. Tick it when creating the VM or, with the VM shut down, in the Options tab (or `"tpm": true` in `POST /api/instances` and `PATCH /api/instances/{id}`). Systems such as Windows 11 ask for one (Windows 11 also checks Secure Boot, which Nidal does not offer yet), and it can be used for disk encryption. The keys live in the VM folder: they follow it when it is cloned, migrated while shut down, moved to another store or restarted by high availability. They are not in snapshots or backups: restoring a backup onto the same VM keeps its keys, but a new VM created from a backup does not have them, so keep the recovery key of the encryption somewhere else. Removing the TPM does not delete the keys, unless you migrate the VM with a local disk while it is off. A VM with a TPM is not live-migrated. The package now depends on `swtpm`. On several nodes, update all of them: one with an earlier version starts the VM without the TPM.
- **v0.25.0**: Secure Boot in the VMs. Tick it when creating a VM with UEFI firmware or, with the VM shut down, in the Options tab (or `"secure_boot": true` in `POST /api/instances`, along with `"firmware": "uefi"`, and in `PATCH /api/instances/{id}`). The VM then only boots systems signed with the Microsoft keys, which includes Windows and the most common Linux distributions. With the TPM of v0.24, it covers the two requirements of Windows 11 that were missing; installing Windows 11 has not been tested yet. A BIOS VM cannot use it, and the firmware is still chosen when creating the VM. Each mode keeps its own UEFI variables, so turning it on or off loses nothing: they follow the VM when it is cloned, migrated or moved to another store, but they are not in snapshots or backups. On several nodes, update all of them: one with an earlier version starts the VM without Secure Boot. The VM page shows the firmware again, which v0.24 had dropped by mistake.
- **v0.26.0**: backups include the UEFI variables and the TPM. Until now they only saved the disks, so if the VM lost its TPM keys, a disk encrypted with them could not be opened without its recovery key. There is nothing to enable: each new backup, by hand or scheduled, also saves them next to its disks, and restoring brings them back. Earlier backups still work: the VM keeps the variables and the TPM it has, and the task log says so. Restoring does not change the VM settings: if you removed the TPM or Secure Boot after the backup, they stay removed. The TPM keys are now in the backup store: anyone who can read that folder or NFS share can read them. Snapshots still leave them out, and "To image" still takes a single disk, so a new VM created from a backup has no keys. On several nodes, update all of them: one with an earlier version only saves and restores the disks.
- **v0.27.0**: restore a backup as a new VM. On the Backups page, "As a new VM" (or `POST /api/backups/{id}/instance` with `{"name": ...}`) creates in one step another VM with all the disks in the backup, its UEFI variables, its TPM and the configuration it had then: CPU, RAM, firmware, network cards, firewall, notes. It works even if the original was deleted, and lets you try a backup without touching it. The new VM starts out shut down, with new MACs and IPs; on the `lan` network it asks for its IP over DHCP, so a fixed IP has to be set again in Hardware. A backup on an NFS store can be restored on any node, and its disks can go to the node's local folder or to a store. The node needs the image the VM was created from; if it is missing, the message says which one. Earlier backups do not carry the configuration: that of the original VM is used if it still exists; otherwise "To image" remains. On several nodes, update all of them.
- **v0.28.0**: outbound firewall rules. Every rule, on a VM or datacenter-wide, now has a direction: incoming (as before) or outgoing, with its destination network (`"direction": "out"` and `"dest"` in the API). Use it to close a port, such as outgoing mail, or to let a VM talk only to what you choose: allow that and end with an outgoing rule that blocks everything. Without outgoing rules the VM reaches everything, as before, and saved rules do not change. Replies to connections that came in, ARP, DHCP and IPv6 neighbour discovery always pass; DNS does not, so in a closed list also allow port 53. Outgoing rules only act when the VM's firewall is on, and destination networks are IPv4. Letting one VM out does not open the way into another: each applies its own rules. On several nodes, update all of them before using these rules: an earlier node rejects them with an error.
- **v0.29.0**: VLAN networks. On the Networks page (or with `POST /api/networks` and `{"name": "dmz", "vlan": 100}`) you create a network for a VLAN of your physical network, and its VMs join it with an IP from its router or a fixed one, as on `lan`. Pick it when creating the VM or when adding or changing a NIC, also with the VM running, and the firewall works the same way. It uses the same bridge as `lan` (`br0`): the switch port of every node must carry that VLAN tagged. Nidal sets up the VLAN on each node when a VM that uses it starts there, without changing `br0`; the host takes no IP on it, so the panel cannot be opened from there. The `lan` network still carries the cable as it is, tagged frames included: to isolate a VM, put it on a VLAN. If the host already uses that same VLAN on `br0` through another interface, the VM does not start and the error says so. A network with VMs cannot be deleted; if you delete it and later restore as a new VM a backup that used it, the VM starts out on the `default` network. On several nodes, update all of them before using VLANs: on an earlier node the VM does not start.
- **v0.30.0**: more internal networks. On the Networks page (or with `POST /api/networks` and `{"name": "test", "cidr": "10.78.0.0/24"}`) you create internal networks besides `default`: Nidal hands out their IPs, each has its own DHCP and its VMs reach the Internet through the host, but they cannot see the VMs of the other internal networks. The subnet must be private, from /16 to /29, and must not overlap with another network's or with one the host is connected to; the gateway is its first IP. Pick them wherever you already picked the network, also with the VM running, and delete them once no VM is left on them. Each node has its own, as with `default`: two VMs of the same internal network on different nodes cannot see each other over it. On several nodes, update all of them before using these networks: on an earlier node the VM does not start. The networks you already had do not change.
- **v0.31.0**: live migration of VMs with a TPM. A running VM with a virtual TPM, such as a Windows 11, can now move to another node without shutting it down, as long as its disks are on an NFS store, like the rest: in the Migrate tab, or `POST /api/instances/{id}/migrate` with `{"node": ..., "online": true}`. The TPM state travels with the RAM, so the guest keeps its keys and an encrypted disk stays open. The target node keeps it in a file of its own and only replaces the VM's once it has received everything: if something fails before that, the VM stays where it was with its keys. As before, with the `host` CPU model both nodes need the same CPU. On several nodes, update all of them: an earlier node refuses to receive a running VM with a TPM. Tested with Debian; Windows has not been tested yet.
- **v0.32.0**: snapshots include the UEFI variables and the TPM. Until now, reverting to a snapshot only brought back the disks, and the TPM and the UEFI boot settings stayed as they were later; now everything goes back together, as when restoring a backup. There is nothing to enable. Earlier snapshots still work, with their disks only, and reverting does not change the VM settings. Live migration is also safer: the source node does not let go of the VM until the target confirms it has loaded all of it; if it cannot, the VM keeps running where it was. On several nodes, update all of them: an earlier node only includes the disks in its snapshots.
- **v0.33.0**: incremental backups. A scheduled job can store only what changed on the disks since its previous backup: tick "Incremental" in Backups, or set `"incremental": true` in `/api/backup-jobs`. QEMU keeps track of the blocks that change while the VM runs, so the backup reads and stores much less. Restoring, creating a new VM and converting to an image work the same from any of them. The backup is a full one the first time, after the VM was shut down or live-migrated, if the VM is off, and whenever there are as many in a row as the job keeps (30 at most). A backup needs the earlier ones it builds on, so Nidal does not let you delete those first, and the job can end up keeping almost twice as many as you ask for. The jobs you already had and manual backups are still full. On several nodes, update all of them before enabling it: on an earlier node those backups fail.
- **v0.34.0**: verifying backups. In Backups, "Verify" (or `POST /api/backups/{id}/verify`) reads a whole backup and tells you whether it can be restored or is damaged; the result and the date stay in the list. For an incremental backup it also checks the earlier ones it builds on, and if one is damaged, all the ones that need it are marked. The scheduled job does not build on a damaged backup: the next one is full. Each new backup stores the SHA-256 checksum of its files in `<backup>.sha256`, which you can also check yourself with `sha256sum -c`. Earlier backups do not have it: only the structure of their disks is checked, which does not catch every kind of damage. Verifying does not touch the backup or stop the VM. On several nodes, update all of them: an earlier one cannot verify and does not store the checksums.
- **v0.35.0**: scheduled backup verification. A scheduled job can verify its own backups when it finishes: tick "Verify the backups when done" in Backups, or set `"verify": true` in `/api/backup-jobs`. It reads the new backups and, roughly every week, the ones it had already verified, because a disk can damage them later. If any is damaged or cannot be read, the job fails, and with `NIDAL_NOTIFY_WEBHOOK` set you get the alert; that day's backup is made anyway. It is off by default because it reads whole backups, which takes time and network on an NFS store. Backups made by hand are still verified by hand.
- **v0.36.0**: watchdog fencing. With high availability, a node that loses contact with the control plane powers off its own HA VMs before another node starts them; until now that relied on its `nidal-server` still being alive and on QEMU exiting when asked, and with a hung NFS it may not exit. With `NIDAL_WATCHDOG=/dev/watchdog` in `/etc/default/nidal` on each secondary node, if it cannot do it the host reboots before the VM starts elsewhere. A hardware watchdog works, and so does the kernel one (`softdog`), which does not cover a completely hung kernel. It only counts while HA VMs are running, and upgrading Nidal or shutting the host down does not trigger it. It is off by default because rebooting the host also powers off its other VMs; with it on, `systemctl stop nidal-server` on a node with running HA VMs reboots it after 40 seconds. If it cannot be used, the log says so and fencing works as before.
- **v0.11.0**: storage migration. In the Hardware tab of a stopped VM, "Move disks" takes all its disks from the node local folder to an NFS store, back, or from one store to another (or `POST /api/instances/{id}/move-store` with `{"store": ...}`). A VM created with a local disk can then be live-migrated or made highly available. The disks are copied first and the source is only deleted once the copy is complete; an HA VM cannot go back to the local folder.
- **Phase 3**: LVM-thin, several projects.
- **Phase 4**: multi-node (v0.4.0, v0.8.0, v0.9.0, v0.10.0 and v0.11.0).

## Contributing

Bug reports, tests on real hardware, translations and code are all welcome, in English or Spanish. Start with [CONTRIBUTING.md](CONTRIBUTING.md), the [good first issues](https://github.com/dms2350/Nidal/labels/good%20first%20issue) or [Discussions](https://github.com/dms2350/Nidal/discussions).

## License

[GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0). If you offer a modified version to others over a network, you must publish its source under the same license.
