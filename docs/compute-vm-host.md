# Preparing a Linux host for VM jobs

A compute node can run each job in a virtual machine of its own (Firecracker).
Only hosts of a hosted pool need this: jobs from your own server run without it,
and a node with no `[microvm]` section never starts a VM.

Root on the host decides whether VMs may start, and says why not. Look at it with

```sh
k2-node status        # one line: "VMs: ..."
```

The line follows a change within a minute. All reasons are listed at once, each as
below. While there is one from sections 1, 2 or 4, no VM starts; one from section 5
only keeps VMs without a network. k2-node never changes these settings itself.

## 1. The machine

| Needed | The line while it's missing |
|---|---|
| KVM | `no /dev/kvm` |
| Nested virtualisation off (next section) | `nested virtualisation is on (...)` |
| A synced clock (chrony or systemd-timesyncd) | `the clock is not synced` |
| util-linux 2.32 or newer, `/usr/bin/setpriv` root's and writable by root only | `the frame worker's launcher: ...` |
| An x86-64 CPU with `kvm_intel` or `kvm_amd` loaded | `nested virtualisation: neither kvm_intel nor kvm_amd is loaded, ...` |

### Turn nested virtualisation off

With it on, a VM could reach the host's own virtualisation code. For Intel (on AMD,
`kvm_amd` in every place):

```sh
echo 'options kvm_intel nested=0' | sudo tee /etc/modprobe.d/kvm_intel.conf
sudo update-initramfs -u      # Debian and Ubuntu: the module may load before that file is read
sudo modprobe -r kvm_intel && sudo modprobe kvm_intel      # with no VM running; or reboot
cat /sys/module/kvm_intel/parameters/nested                # N or 0
```

If the module is built into the kernel, put `kvm_intel.nested=0` on the kernel's
command line instead and reboot.

## 2. The data volume

An XFS filesystem with reflinks, mounted with project and user quotas
(`prjquota,usrquota`). Images, disks and VMs live there.

| Needed | The line while it's missing |
|---|---|
| The folder is there, on XFS | `per-VM disk quota: VM data volume not mounted: ...` |
| Both quota options | `per-VM disk quota: the data volume is not mounted with prjquota and usrquota (enforced)` |
| Both quotas enforced by the kernel | `per-VM disk quota: the kernel reports ... off on the data volume` |

## 3. k2-node

Install it with the volume's mount point, so that its root service waits for the
mount at boot:

```sh
sudo k2-node setup --vm-data-dir /srv/vms
```

Don't pass `--no-job-wall`: it removes `/etc/k2-node/jobs.toml`, where the next
section goes. When nested virtualisation is on, setup ends with a line that says so.

## 4. `[microvm]`

In `/etc/k2-node/jobs.toml` (root's, writable by root only):

```toml
[microvm]
firecracker = "/usr/local/libexec/k2-vm/firecracker"
jailer = "/usr/local/libexec/k2-vm/jailer"
data_dir = "/srv/vms"
host = "vm-host-1"            # this host's id, as the pool's grants name it
max_vms = 32                  # VMs at once (the default)

[[microvm.grant_keys]]        # who may start VMs: the pool's key
kid = "grant-1"
public_key = """
-----BEGIN PUBLIC KEY-----
...
-----END PUBLIC KEY-----
"""

[[microvm.image_keys]]        # who signs guest images; never a grant key
kid = "image-1"
public_key = """..."""
```

| Needed | The line while it's missing |
|---|---|
| Valid values | `[microvm] ...`, with the field |
| A grant key, an image key, a host id | `no grant key is pinned`, `no image key is pinned`, `no host id` |

### Sizes

Each size is twice the one before:

| Size | vCPUs | Guest RAM | Scratch disk | Network, each way | Disk, all drives |
|---|---|---|---|---|---|
| S | 2 | 4 GiB | 20 GiB | 100 Mbit/s | 100 MB/s |
| M | 4 | 8 GiB | 40 GiB | 200 Mbit/s | 200 MB/s |
| L | 8 | 16 GiB | 80 GiB | 400 Mbit/s | 400 MB/s |
| XL | 16 | 32 GiB | 160 GiB | 800 Mbit/s | 800 MB/s |

S, M and L are offered wherever VMs start. XL is offered only where its scratch
template, `<data_dir>/templates/scratch-xl.ext4`, is there (see the empty disks
below): until then Ready lists only S, M and L. A k2-node or k5c-svc that has no XL
can't read a Ready that lists it, so make that template only once both k2-node
services and k5c-svc run a release with XL.

### Memory

Each VM's unit may use its guest's RAM and an overhead: `mem_overhead_mib` in
`[microvm]` (128 by default, 32-1024) for the VMM, plus an eighth of the guest's RAM.
The VMM writes the guest's disks through the host's page cache, which is charged to
the VM's unit and grows with the VM's size; with too little room for it, a guest
that fills its RAM while it writes can be killed by the host. By default:

| Size | Guest RAM | Overhead | The unit's `MemoryMax` |
|---|---|---|---|
| S | 4096 MiB | 640 MiB | 4736 MiB |
| M | 8192 MiB | 1152 MiB | 9344 MiB |
| L | 16384 MiB | 2176 MiB | 18560 MiB |
| XL | 32768 MiB | 4224 MiB | 36992 MiB |

Root's Ready names each size's overhead, and k5c-svc counts it for every VM.

k2-node 0.47.5 and 0.47.6 add no share of the guest's RAM. With them, set
`mem_overhead_mib = 1024` in `[microvm]` and `vm_overhead_mib = 1024` in k5c-svc's
`[capacity]`. The same jobs.toml works with every one of these releases: there is no
new key.

Three things are checked only when a VM starts, so `VMs: ready` doesn't cover them:

- **Firecracker and its jailer** at the two paths. Without them a start fails with
  `start k2vm-...`.
- **The guest image**: `<data_dir>/images/<version>/` with `vmlinux`, `rootfs.ext4`,
  `toolchain.ext4` and a signed `manifest.json`, all root's and writable by root only.
  A start says `image_missing`, `image_bad`, `image_bad_signature` or
  `image_key_unknown`.
- **The empty disks**: `<data_dir>/templates/` with `scratch-s.ext4`, `scratch-m.ext4`,
  `scratch-l.ext4` and `cache.ext4`. A start says `vm_disk_missing`.
  `scripts/pool-image/mk-templates.sh <data_dir>/templates` makes them, and
  `scratch-xl.ext4`; without that one, an XL start says `vm_not_ready`.

## 5. The network, if VMs get one

Without `[microvm.net]` VMs have no network, and the line says `ready, network none
only: no [microvm.net]: VMs get network none only`.

```toml
[microvm.net]
uplink = "eth0"                     # the interface their traffic leaves by
vm_range = "10.213.0.0/16"          # private; a /30 for each VM
pool_home = ["203.0.113.10"]        # the pool's own addresses
infra = ["203.0.113.0/24"]          # never reachable from a VM; pool_home is inside it
```

Then restart root's service, which loads the host's own table at its start:
`sudo systemctl restart k2-node-admin.service`.

| Needed | The line while it's missing (after `ready, network none only: `) |
|---|---|
| nftables | `nft: ...` |
| ARP tables in nftables | `nft can't load an arp table here, ...` |
| Room in connection tracking: `max_flows` (4096) x `max_vms` + 65536, so 196608 by default | `nf_conntrack_max ... is below ...` |
| Connections removable by mark | `a VM's flows couldn't be removed at its release ...` |
| No IPv6 forwarding | `IPv6 forwarding is on ...` |
| No other firewall table that drops forwarded traffic | `a forward drop ... doesn't own would drop VM traffic: ...` |
| The uplink | `the uplink ... isn't here` |
| `net.ipv4.ip_forward` at 0 when k2-node's root service starts: nothing else routes here (Docker, libvirt) | `the k2vm_host table isn't loaded ...` |
