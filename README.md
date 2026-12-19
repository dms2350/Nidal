<p align="center">
  <img src="docs/assets/logo.svg" alt="Nidal logo: a nest with three eggs" width="160">
</p>

# Nidal

Lightweight virtualization platform written in Rust to run KVM virtual machines on Linux servers, from a single-node homelab to a small cluster. One binary, a web UI, a REST API and a CLI. No Node.js, no database server and no extra runtime on the host.

*[Leer en español](README.es.md)*

> **Status: experimental (v0.2.4).** Single node, with web UI, API and CLI, installable from its own ISO. Not meant for production yet.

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
sudo apt install ./nidal_0.2.4-1_amd64.deb      # pulls QEMU, OVMF, xorriso, nftables...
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
- Bridge + NAT network with automatic IPs; Docker's `FORWARD DROP` is detected and handled.
- REST API with OpenAPI (`/api/openapi.json`), HTTPS only, session cookie or revocable API tokens; `Origin` checked on cookie sessions.
- Post-quantum TLS: hybrid X25519 + ML-KEM-768 key exchange is preferred (with classic fallback for old clients), protecting recorded traffic against future quantum decryption.
- Reconciliation at start and every 30 s between the database and what really runs on the host.

### Windows guests

Create the VM from the Windows ISO and attach `virtio-win*.iso` as the second CD (the wizard suggests it). During setup choose *Load driver* and pick `viostor` from the virtio-win CD to see the disk; install `NetKVM` (network) afterwards. The installer has no DHCP: the VM detail page shows the IP, gateway and DNS to type in by hand.

## Build from source

```bash
sudo apt install -y qemu-system-x86 qemu-utils ovmf xorriso nftables build-essential git curl netcat-openbsd jq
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
- **Phase 3**: LVM-thin, snapshots, backups, projects with RBAC and quotas, per-VM firewall.
- **Phase 4**: multi-node.

## License

[GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0). If you offer a modified version to others over a network, you must publish its source under the same license.
