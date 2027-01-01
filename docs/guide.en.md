# Installation and first steps

*[Leer en español](guia.es.md)*

From an empty machine to a running VM with a backup. At the end there is a list of what is [not tested](#what-is-not-tested): read it before trusting Nidal with anything important. Nidal is experimental.

## 1. What you need

- A 64-bit x86_64 machine with virtualization (almost any since 2010) and a disk of 16 GB or more, which **is erased completely**.
- At least 4 GB of RAM. Each VM uses its own: 16 GB is enough for several.
- A network cable. The installer does not set up wifi.
- A USB stick of 2 GB or more, and a monitor and keyboard just for installing.

## 2. Set up the BIOS

When you turn it on, enter the BIOS or UEFI (usually Del, F2 or F10) and enable virtualization:

| Processor | What it is called | Where it usually is |
|---|---|---|
| AMD | SVM Mode | Advanced, CPU configuration, or "OC" |
| Intel | Intel Virtualization Technology or VT-x | Advanced, CPU configuration |

Without it Nidal installs, but it starts no VMs and says so in the summary. The IOMMU (AMD-Vi or VT-d) is only for giving PCI cards to a VM, which Nidal cannot do yet: you do not need it.

## 3. Install

1. Download the ISO and `SHA256SUMS` from the [latest release](https://github.com/dms2350/Nidal/releases/latest), and check that it arrived intact: `sha256sum -c SHA256SUMS --ignore-missing`. On Windows, use `Get-FileHash` and compare by eye.
2. Write it to the USB stick with balenaEtcher, with Rufus in **DD mode**, or with `dd`.
3. Boot from the stick and answer: keyboard, disk, network, name, time zone and password. DHCP is fine to start with; for a server a fixed IP is better, and you can also set it later in "Host network".
4. Confirm by typing the name of the disk. When it finishes, remove the stick and reboot.
5. The screen shows the address: `https://<ip>:8443`. Open it from another machine. The browser warns you because your own Nidal signs the certificate: accept the exception. Log in as `admin` with the password you set.

Do you already have a Debian 13 or an Ubuntu 24.04? Install the `.deb`: see the [README](../README.md#install-on-an-existing-debian-13--ubuntu-2404).

## 4. The first VM

The quick way is a "cloud" image, a Linux that is already installed:

1. In "Images", "Download with one click", press "Debian 13" or an Ubuntu. Nidal gets the latest version from its official website and checks that it arrived intact.
2. Another distribution? Paste its address in "Download by URL", or upload its file in "Import a disk".
3. "Create VM": choose that image. The next step shows what is free on the host and suggests a size.
4. In "Access", paste your public SSH key. If you have none, `ssh-keygen -t ed25519` creates it; the public one is the file ending in `.pub`. **Without a key you will not be able to log in** to a cloud image: it has no password.
5. Create the VM. In less than a minute its page shows the command to log in, `ssh nidal@<ip>`, with a button to copy it.

Each VM has a number before its name, like 100 (web). Use it to search for the VM and to name it in the CLI.

On the `default` network the VM reaches the internet, but it can only be reached from the node itself. To see it from your network like any other machine, choose the `lan` network when creating it.

To install from an ISO (Windows, for example), upload it in "Images" and choose it in "Create VM". Windows also needs the `virtio-win` ISO as a second CD if you want its fast drivers.

### A container instead of a VM (in testing)

For a Linux service that does not need a whole machine, a container uses far less. It isolates less than a VM, because it shares the kernel of the host: for anything you do not trust, use a VM.

1. Click "Create container" and download a template right there; Alpine takes a few seconds.
2. Set a root password, or your SSH key: with the key, the SSH server is installed on the first boot.
3. Choose CPU, RAM, disk and network. You log in through the "Console" tab, or with `ssh root@IP` if you set the key.

Its backups, snapshots and clones are like those of a VM (section 5), and in "Hardware" you can add more disks and folders of the host. You can use Docker inside without changing anything.

## 5. Backups

1. On the page of the VM, make a backup. There is no need to stop it.
2. In "Backups", create a scheduled job: which days, at what time and how many to keep.
3. **A backup on the same disk does not save you from a broken disk.** Add an NFS, an S3 or another disk in "Stores", and choose it in the job.
4. Try to restore before you need it: in "Backups", restoring as a new VM does not touch the original.

## 6. Upgrade

"About" tells you when there is a new version and installs it with one button. VMs keep running; the web UI is away for a few seconds. Before changing the database, a copy is kept in `/var/lib/nidal/backups`. Debian updates are on the page of the node. With several nodes, upgrade them all.

## 7. Open the page without the browser warning (optional)

You need a name of your own: a free one from DuckDNS or a domain in Cloudflare.

1. Point the name to the IP of this machine in your network, on the DuckDNS or Cloudflare website (without its proxy, the grey cloud). Some routers do not let an internet name lead to a home IP ("DNS rebinding"): allow it for that name.
2. In "Certificate", "Automatic certificate", enter the domain, the provider, its token and an email. Start with the staging environment.
3. "See the terms", read them, accept them and save.
4. "Request the certificate". It takes about a minute; the steps are in "Tasks".
5. If it went well, change to "Let's Encrypt", accept the terms again, save and request it once more. Open `https://your-name:8443`.

It renews by itself. The name stays in public certificate logs, even if the page can only be reached from your home.

## 8. Common problems

| What happens | What to do |
|---|---|
| The machine cannot start VMs: `/dev/kvm` is missing | Enable SVM or VT-x in the BIOS (step 2). If Nidal runs inside another VM, enable nested virtualization |
| It turned itself off | The battery of the motherboard may be flat: if the clock is also late, replace it |
| I changed the IP of the host and cannot get back in | Wait one minute: unconfirmed, it goes back by itself. If you had already confirmed it, on the screen of the host, as root: `nidal-server --recover-network` |
| The web UI does not open | Check the `https://` and port 8443. On the node: `systemctl status nidal-server` and `journalctl -u nidal-server -n 50` |
| There is no memory left on the node | Stop another VM or lower the RAM of this one. Nidal keeps some for the host |
| I cannot log in to the VM over SSH | Use the user `nidal` and the key you pasted. On the `default` network, connect from the node |
| The VM has no IP on the `lan` network | Your router gives it. Inside Hyper-V or VirtualBox you must allow other MACs: see the [README](../README.md#install-from-the-iso) |
| I forgot the password and I am the only administrator | There is no way yet to change it without logging in. Have a second administrator |
| A container gives disk errors (Input/output error) | The disk of the node filled up. Make room, then shut it down and start it: its data is still there |
| I lost the phone with the second factor | Use a recovery key or, on the node, `nidal-server --remove-2fa <user>` |

## What is not tested

- Containers on a real machine: a first try with v0.67.0; its fixes, in v0.67.1, only in virtual machines with Debian 13.
- Changing the network or the firewall of a real machine: only in virtual machines installed from the ISO.
- Waking a real machine over the network, and removing a store from a physical disk: only with test disks.
- Automatic certificates with the real Let's Encrypt, DuckDNS and Cloudflare: only with simulated ones.
- Installing on a real machine has been done once, on a Ryzen 5 booting with BIOS. With UEFI, only in virtual machines.
- Several real servers at once: replication, live migration and high availability are tested with two nodes on one machine or in virtual machines.
- Installing a whole Windows, and shared folders in Windows.
- Hundreds of running VMs at once. With 500 stopped ones, the web UI and the API respond well.
