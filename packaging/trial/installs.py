#!/usr/bin/env python3
"""Systems installed from their disc in a machine of the package installed here, and then used. Windows is in windows_new.py.

    sudo packaging/trial/installs.py --throwaway --work DIR [--memory MIB] NAME[-bios][-MODEL][-4g]

The machine is the one that is recommended for that system (crates/oxhive-vm/src/systems.json), as the page proposes it. Each installer is answered in the way that its authors give to install without a person, or
with what their manual says to write in its console, or by its own questions: then somebody (person.py) reads the screen and presses the keys.
After it: without the disc it starts from its disk, somebody goes in, and it is switched off from the page, given a disk while it runs, suspended,
taken back to a snapshot and made again from a backup, and what was written before has to be there each time. With a desktop, somebody logs in, and its
screen has to follow the window of a browser and the mouse to land where it is pressed. With -bios its screen in a browser and Secure Boot are left out, -e1000 or
another model gives it that network card, and -4g that memory. Those of 32 bits (NAME-32) always have BIOS, and it is seen how much memory they can use.

An installer that asks to accept a licence is left there. Pictures stay in DIR/screens, and a person has to look at them.
Needs KVM, root, tesseract, python3-pil, dosfstools, mtools, openssl, Node 22, Chrome and a way to the Internet. Only for a computer that is thrown away after."""
import argparse, calendar, concurrent.futures, json, os, re, secrets, shlex, shutil, socket, subprocess, sys, threading, time, traceback, urllib.request

sys.dont_write_bytecode = True
import cards, installed as t, systems
from agent import Inside
from installed import check, sh, wait
from machines import Node, title
from person import Lost, Person, Web, plain, read, within
from PIL import Image

ID, PORT, WEB = 9500, 2201, 8099
# The node, as a machine with NAT sees it.
HERE = f"http://10.0.2.2:{WEB}"
HOST = "trial-host"
# What a BSD calls each network card. The one of Realtek is the newer one, 8139C+.
CARDS = {"e1000": ("em0", "wm0"), "e1000e": ("em0", "wm0"), "rtl8139": ("re0", "re0"), "vmxnet3": ("vmx0", "vmx0")}

systems.DISCS |= {
    "netbsd": (*systems.DISCS["netbsd"], "SHA512"),
    "freebsd-disc": (f"{systems.BSD}/ISO-IMAGES/15.2/", r"FreeBSD-15\.2-RELEASE-amd64-disc1\.iso"),
}

# Run by the administrator of the new system, inside it: the way in for the trial.
ACCESS = """umask 077
mkdir -p /root/.ssh
echo 'KEY' >>/root/.ssh/authorized_keys
f=/etc/ssh/sshd_config
[ ! -f $f ] || { grep -v '^ *PermitRootLogin' $f >/tmp/sshd.new; { echo 'PermitRootLogin prohibit-password'; cat /tmp/sshd.new; } >$f; rm /tmp/sshd.new; }
"""
# Two partitions, or one with BIOS, and the new system in /mnt. EFI says where the first one goes.
PARTS = """set -ex
D=/dev/vda
if [ -d /sys/firmware/efi ]; then
  printf 'label: gpt\\nsize=512M, type=U\\ntype=L\\n' | sfdisk $D
  sleep 2; mkfs.vfat -F 32 ${D}1; R=${D}2
else
  printf 'label: dos\\nstart=2048, type=83, bootable\\n' | sfdisk $D
  sleep 2; R=${D}1
fi
mkfs.ext4 -q -F $R
mount -t ext4 $R /mnt || { dmesg | tail -5; exit 1; }
[ ! -d /sys/firmware/efi ] || { mkdir -p /mnt$EFI; mount ${D}1 /mnt$EFI; }
"""
FSTAB = """echo "UUID=$(blkid -s UUID -o value $R) / ext4 defaults 0 1" >/mnt/etc/fstab
[ ! -d /sys/firmware/efi ] || echo "UUID=$(blkid -s UUID -o value ${D}1) $EFI vfat defaults 0 2" >>/mnt/etc/fstab
"""

ALPINE = """cat >/tmp/answers <<'E'
KEYMAPOPTS="us us"
HOSTNAMEOPTS="-n HOST"
DEVDOPTS=mdev
INTERFACESOPTS="auto lo
iface lo inet loopback

auto eth0
iface eth0 inet dhcp
"
TIMEZONEOPTS="-z UTC"
PROXYOPTS=none
APKREPOSOPTS="-1"
USEROPTS=none
SSHDOPTS="-c openssh"
ROOTSSHKEY="KEY"
NTPOPTS="-c chrony"
DISKOPTS="-m sys /dev/vda"
LBUOPTS=none
APKCACHEOPTS=none
E
export ERASE_DISKS=/dev/vda
setup-alpine -e -f /tmp/answers </dev/null
"""
VOID = "EFI=/boot/efi\n" + PARTS + """xbps-install -Syu xbps
P=grub; [ ! -d /sys/firmware/efi ] || P=grub-x86_64-efi
mkdir -p /mnt/var/db/xbps/keys
cp /var/db/xbps/keys/* /mnt/var/db/xbps/keys/
XBPS_ARCH=x86_64 xbps-install -Sy -r /mnt -R https://repo-default.voidlinux.org/current base-system $P
for m in dev proc sys run; do mkdir -p /mnt/$m; mount --rbind /$m /mnt/$m; done
cp /etc/resolv.conf /mnt/etc/
""" + FSTAB + """echo HOST >/mnt/etc/hostname
echo 'en_US.UTF-8 UTF-8' >>/mnt/etc/default/libc-locales
for s in dhcpcd sshd acpid; do ln -sf /etc/sv/$s /mnt/etc/runit/runsvdir/default/; done
chroot /mnt grub-install $([ -d /sys/firmware/efi ] && echo --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=Void || echo $D)
chroot /mnt xbps-reconfigure -fa
cp /tmp/access /mnt/tmp/access; chroot /mnt sh /tmp/access
"""
ARCH = "EFI=/boot\n" + PARTS + """until systemctl is-active pacman-init; do sleep 3; done
pacstrap -K /mnt base linux openssh grub efibootmgr </dev/null
genfstab -U /mnt >>/mnt/etc/fstab
echo HOST >/mnt/etc/hostname
echo 'en_US.UTF-8 UTF-8' >>/mnt/etc/locale.gen
echo LANG=en_US.UTF-8 >/mnt/etc/locale.conf
printf '[Match]\\nType=ether\\n[Network]\\nDHCP=yes\\n' >/mnt/etc/systemd/network/20-wired.network
ln -sf /usr/share/zoneinfo/UTC /mnt/etc/localtime
arch-chroot /mnt locale-gen
arch-chroot /mnt systemctl enable sshd systemd-networkd systemd-resolved systemd-timesyncd
ln -sf ../run/systemd/resolve/stub-resolv.conf /mnt/etc/resolv.conf
arch-chroot /mnt grub-install $([ -d /sys/firmware/efi ] && echo --target=x86_64-efi --efi-directory=/boot --bootloader-id=GRUB || echo $D)
arch-chroot /mnt grub-mkconfig -o /boot/grub/grub.cfg
cp /tmp/access /mnt/root/access; arch-chroot /mnt sh /root/access
"""
NIXOS = "EFI=/boot\n" + PARTS + """nixos-generate-config --root /mnt
if [ -d /sys/firmware/efi ]; then L='boot.loader.systemd-boot.enable = true; boot.loader.efi.canTouchEfiVariables = true;'; else L='boot.loader.grub.device = "/dev/vda";'; fi
cat >/mnt/etc/nixos/configuration.nix <<E
{ config, lib, pkgs, ... }: {
  imports = [ ./hardware-configuration.nix ];
  $L
  networking.hostName = "HOST";
  services.openssh.enable = true;
  users.users.root.openssh.authorizedKeys.keys = [ "KEY" ];
  system.stateVersion = "26.05";
}
E
nixos-install --no-root-passwd </dev/null
"""
SLACKWARE = "EFI=/boot/efi\n" + PARTS + """mkdir -p /cd
mount -o ro /dev/sr0 /cd
for s in a ap l n; do installpkg --root /mnt --terse /cd/slackware64/$s/*.t?z; done
for m in dev proc sys; do mount --rbind /$m /mnt/$m; done
echo "$R / ext4 defaults 1 1" >/mnt/etc/fstab
echo "devpts /dev/pts devpts gid=5,mode=620 0 0
proc /proc proc defaults 0 0
tmpfs /dev/shm tmpfs nosuid,nodev,noexec 0 0" >>/mnt/etc/fstab
echo HOST.trial >/mnt/etc/HOSTNAME
sed -i 's/^USE_DHCP\\[0\\]=.*/USE_DHCP[0]="yes"/' /mnt/etc/rc.d/rc.inet1.conf
ln -sf /usr/share/zoneinfo/UTC /mnt/etc/localtime
K=$(cd /mnt/boot; ls vmlinuz-huge-[0-9]* | head -1)
if [ -d /sys/firmware/efi ]; then
  echo "${D}1 $EFI vfat defaults 1 0" >>/mnt/etc/fstab
  mkdir -p /mnt/boot/efi/EFI/Slackware
  cp /mnt/boot/$K /mnt/boot/efi/EFI/Slackware/vmlinuz
  cp /mnt/boot/elilo-x86_64.efi /mnt/boot/efi/EFI/Slackware/elilo.efi
  printf 'prompt\\ntimeout=30\\ndefault=slack\\nimage=vmlinuz\\n  label=slack\\n  read-only\\n  append="root=%s vga=normal ro"\\n' $R >/mnt/boot/efi/EFI/Slackware/elilo.conf
  chroot /mnt efibootmgr -c -d $D -p 1 -l '\\EFI\\Slackware\\elilo.efi' -L Slackware
else
  # LILO only knows the disks of its time: how many partitions this one can have is said to it.
  printf 'disk=%s\\n  bios=0x80\\n  max-partitions=15\\nboot=%s\\ncompact\\nlba32\\nprompt\\ntimeout=30\\nvga=normal\\nimage=/boot/%s\\n  root=%s\\n  label=slack\\n  read-only\\n' $D $D $K $R >/mnt/etc/lilo.conf
  chroot /mnt lilo
fi
cp /tmp/access /mnt/tmp/access; chroot /mnt sh /tmp/access
"""
# Without DISTRIBUTIONS it brings the packages of its base from the network, and at the beginning it forgets who gives the names there.
FREEBSD = """cp /tmp/names /etc/resolv.conf
export nonInteractive=YES
export ZFSBOOT_DISKS=vtbd0
export ZFSBOOT_VDEV_TYPE=stripe
export ZFSBOOT_CONFIRM_LAYOUT=0
export ZFSBOOT_PARTITION_SCHEME="GPT (BIOS+UEFI)"
export ZFSBOOT_SWAP_SIZE=1g
#!/bin/sh
sysrc hostname=HOST ifconfig_vtnet0=DHCP sshd_enable=YES ntpd_enable=YES ntpd_sync_on_start=YES
""" + ACCESS
# The one of 32 bits has its sets in the disc, and ZFS is not for it.
FREEBSD_32 = re.sub("(export ZFSBOOT.*\n)+", 'export DISTRIBUTIONS="kernel.txz base.txz"\nexport PARTITIONS=vtbd0\n', FREEBSD)
OPENBSD = """System hostname = HOST
Password for root account = *************
Public ssh key for root account = KEY
Allow root ssh login = prohibit-password
Do you expect to run the X Window System = no
What timezone are you in = UTC
Location of sets = cd0
Set name(s) = done
Directory does not contain SHA256.sig. Continue without verification = yes
"""
NETBSD = """dkctl ld0 makewedges; sleep 2
for d in dk0 dk1 dk2 ld0a; do mount /dev/$d /mnt 2>/dev/null && { [ -f /mnt/etc/rc.conf ] && break; umount /mnt; }; done
[ -f /mnt/etc/rc.conf ] || { dkctl ld0 listwedges; mount; exit 1; }
sed -i -e 's/^rc_configured=.*/rc_configured=YES/' /mnt/etc/rc.conf
echo 'hostname=HOST
dhcpcd=YES
sshd=YES
ntpd=YES
powerd=YES' >>/mnt/etc/rc.conf
cp /tmp/access /mnt/tmp/access; chroot /mnt sh /tmp/access
"""

KICKSTART = """text
lang en_US.UTF-8
keyboard us
timezone UTC --utc
network --bootproto=dhcp --hostname=HOST
url --url=https://repo.almalinux.org/almalinux/9/BaseOS/x86_64/os/
repo --name=appstream --baseurl=https://repo.almalinux.org/almalinux/9/AppStream/x86_64/os/
rootpw --iscrypted HASH
zerombr
ignoredisk --only-use=vda
clearpart --all --initlabel --drives=vda
autopart
bootloader
firstboot --disable
poweroff
%packages
@^minimal-environment
%end
%post
curl -s WEB/access >/tmp/access; sh /tmp/access; restorecon -R /root/.ssh
%end
"""
AUTOINSTALL = """#cloud-config
autoinstall:
  version: 1
  locale: en_US.UTF-8
  keyboard: {layout: us}
  identity: {hostname: HOST, username: trial, password: 'HASH'}
  ssh: {install-server: true, allow-pw: false}
  storage: {layout: {name: direct, match: {size: largest}}}
  shutdown: poweroff
  late-commands:
    - wget -qO /target/root/access WEB/access || curl -s WEB/access -o /target/root/access
    - curtin in-target -- sh /root/access
"""
AGAMA = """{"product": {"id": "openSUSE_Leap"},
 "root": {"password": "HASH", "hashedPassword": true, "sshPublicKey": "KEY"},
 "hostname": {"static": "HOST"},
 "storage": {"drives": [{"search": "/dev/vda", "partitions": [{"search": "*", "delete": true}, {"generate": "default"}]}]}}
"""
PRESEED = """d-i debian-installer/locale string en_US.UTF-8
d-i keyboard-configuration/xkb-keymap select us
d-i netcfg/choose_interface select auto
d-i netcfg/get_hostname string HOST
d-i netcfg/hostname string HOST
d-i netcfg/get_domain string
d-i hw-detect/load_firmware boolean false
d-i mirror/country string manual
d-i mirror/http/hostname string MIRROR
d-i mirror/http/directory string FOLDER
d-i mirror/http/proxy string
d-i passwd/root-login boolean true
d-i passwd/root-password-crypted password HASH
d-i passwd/make-user boolean true
d-i passwd/user-fullname string trial
d-i passwd/username string trial
d-i passwd/user-password-crypted password HASH
d-i clock-setup/utc boolean true
d-i time/zone string Etc/UTC
d-i clock-setup/ntp boolean true
d-i partman-auto/disk string /dev/vda
d-i partman-auto/method string regular
d-i partman-auto/choose_recipe select atomic
d-i partman-partitioning/confirm_write_new_label boolean true
d-i partman/choose_partition select finish
d-i partman/confirm boolean true
d-i partman/confirm_nooverwrite boolean true
tasksel tasksel/first multiselect TASKS
d-i pkgsel/upgrade select none
popularity-contest popularity-contest/participate boolean false
d-i grub-installer/only_debian boolean true
d-i grub-installer/with_other_os boolean true
d-i grub-installer/bootdev string /dev/vda
d-i preseed/late_command string wget -O /target/root/access WEB/access && in-target sh /root/access; in-target systemctl enable ssh || true
d-i finish-install/reboot_in_progress note
d-i debian-installer/exit/poweroff boolean true
"""
UBIQUITY = """ubiquity debian-installer/locale string en_US.UTF-8
ubiquity keyboard-configuration/layoutcode string us
ubiquity netcfg/get_hostname string HOST
ubiquity ubiquity/use_nonfree boolean false
ubiquity partman-auto/disk string /dev/vda
ubiquity partman-auto/method string regular
ubiquity partman-auto/choose_recipe select atomic
ubiquity partman-partitioning/confirm_write_new_label boolean true
ubiquity partman/choose_partition select finish
ubiquity partman/confirm boolean true
ubiquity partman/confirm_nooverwrite boolean true
ubiquity clock-setup/utc boolean true
ubiquity time/zone string Etc/UTC
ubiquity passwd/user-fullname string trial
ubiquity passwd/username string trial
ubiquity passwd/user-password-crypted password HASH
ubiquity passwd/auto-login boolean false
ubiquity user-setup/encrypt-home boolean false
ubiquity ubiquity/summary note
ubiquity ubiquity/reboot boolean false
ubiquity ubiquity/poweroff boolean true
"""
MINT = """cat >/tmp/preseed <<'E'
""" + UBIQUITY + """E
sudo debconf-set-selections /tmp/preseed
export DISPLAY=${DISPLAY:-:0}
nohup sudo -E ubiquity --automatic gtk_ui >/tmp/ubiquity.log 2>&1 </dev/null &
sleep 5
"""
# In a desktop that is just installed, by whoever installed it: from its terminal, with the password that was chosen.
OPEN = """if command -v apt-get && [ ! -x /usr/sbin/sshd ]; then apt-get update -q; apt-get install -qy openssh-server; fi </dev/null
curl -sfo /tmp/access WEB/access || wget -qO /tmp/access WEB/access || fetch -qo /tmp/access WEB/access
sh /tmp/access
[ -x /usr/sbin/sysrc ] && sysrc sshd_enable=YES && service sshd keygen && service sshd restart
# If it has a firewall from the start, as GhostBSD may: only this way in is opened, now and in each start.
[ -x /sbin/ipfw ] && [ -x /usr/sbin/sysrc ] && { sysrc -a | grep -E '^(firewall|pf|ipf)'; ipfw list | head -12; echo 'ipfw -q add 50 allow tcp from any to me 22; ipfw -q add 51 allow tcp from me 22 to any' >>/etc/rc.local; sh /etc/rc.local; sockstat -4l | grep 22; }
[ -x /usr/sbin/sysrc ] && cat >/tmp/how <<'E'
{ grep ^hosts /etc/nsswitch.conf; time -h getent hosts 10.0.2.2; ipfw show | head -12; service -e; ls -ld / /root /root/.ssh /root/.ssh/*; sshd -T | grep -iE 'permitroot|pubkey|authorizedkeysf|allow|deny|strict|blacklist'; grep -v '^#' /etc/hosts.allow; netstat -rn4; ifconfig; tail -20 /var/log/auth.log; } >/tmp/said 2>&1
h=WEB; h=${h#http://}
{ printf 'POST /%s HTTP/1.0\r\ncontent-length: %s\r\n\r\n' $1 $(wc -c </tmp/said); cat /tmp/said; } | nc -w 5 ${h%:*} ${h#*:}
E
[ ! -f /tmp/how ] || { sh /tmp/how at-first; (sleep 60; sh /tmp/how after-a-minute) >/dev/null 2>&1 & }
restorecon -R /root/.ssh 2>/dev/null
systemctl enable --now ssh 2>/dev/null || systemctl enable --now sshd
curl -s WEB/end || wget -qO- WEB/end || fetch -qo - WEB/end
"""


def d_i(me, it):
    """Its menu has "Automated install" among the advanced options, which asks where the answers are."""
    if it.name == "devuan":
        me.steps(("Automated install", "4", "~4"), seconds=120)
        me.look()
        if me.has("Automated install"):
            me.do("ret")
    elif it.name == "kali" and it.bios:
        me.steps(("Advanced options", "esc", "~3", f"=/install.amd/vmlinuz initrd=/install.amd/initrd.gz auto=true priority=critical url={HERE}/answers.cfg", "~2"), seconds=120)
        me.keep("what is told to it")
        me.do("ret")
    elif it.name == "kali":
        # Its automated install has some answers of its own, and does not ask for others.
        me.steps(("Advanced options", "c", "~3", f"=linux /install.amd/vmlinuz auto=true priority=critical url={HERE}/answers.cfg", "ret", "~4", "=initrd /install.amd/initrd.gz", "ret", "~6"), seconds=120)
        me.keep("what is told to it")
        me.do("=boot", "ret")
    else:
        # With BIOS the letter only goes to that line.
        enter = ["~1", "ret"] * it.bios
        me.steps(("Advanced options", "a", *enter), ("Automated install", "a", *enter), seconds=120)
    me.follow([("preconfiguration file", [f"={HERE}/answers.cfg", "ret"]), ("Select init system", ["ret"]), ("Requesting system poweroff", ["~60", it.halted])], it.off, 3600)


def stuck(me):
    """It is installed, and its live system cannot read its own disc any more to end: whoever is there cuts the power."""
    print("    IT DOES NOT SWITCH ITSELF OFF: its installer gave its disc back, and still reads it", flush=True)
    me.api.said("POST", f"/vms/{ID}/power/stop")


# What Oxhive gives to a machine besides what a QEMU written by hand has, to take it away piece by piece.
PIECES = {"virtio-mem": "virtio-mem", "balloon": "virtio-balloon", "virtio-serial": "virtio-serial|virtserialport", "usb": "qemu-xhci|usb-tablet", "ports": "pcie-root-port", "memory to come": "virtio-mem"}


def read_or(path):
    try:
        with open(path) as f:
            return f.read()
    except OSError:
        return ""


def its_line():
    """The orders with which QEMU runs the machine."""
    for n in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open(f"/proc/{n}/cmdline") as f:
                words = f.read().split("\0")[:-1]
        except OSError:
            continue
        if words and "qemu-system" in words[0] and f"oxhive-{ID}" in words:
            return words
    return []


def by_hand(line, disk, without):
    """The same machine with nobody who controls it, on another disk, and without one of its pieces."""
    sandbox, without = "sandbox" in without, without.split(",")[0]
    out, n = [line[0]], 1
    while n < len(line):
        if n + 1 == len(line) or line[n + 1].startswith("-"):
            n += 1
            continue
        k, v = line[n], line[n + 1]
        n += 2
        if k in ("-name", "-qmp", "-vnc", "-monitor", "-add-fd") or k == "-sandbox" and not sandbox or k == "-device" and without in PIECES and re.match(PIECES[without], v):
            continue
        if k == "-mon" or k == "-chardev" and "id=qmp" in v or without == "serial port" and k == "-serial" or without == "memory to come" and k == "-object" and "id=more" in v:
            continue
        if k == "-chardev" and v.startswith("socket,"):
            name = re.search(r"id=([^,]+)", v)[1]
            # With nobody at the other end, as they are most of the time.
            v = f"socket,id={name},path={disk}.{name},server=on,wait=off" if without != "what listens" else f"null,id={name}"
        elif k == "-drive" and (name := re.search(r"id=disk\d+", v)):
            v = f"if=none,{name[0]},format=qcow2,discard=unmap,file={disk}"
        elif k == "-netdev":
            v = re.sub(r",hostfwd=[^,]+", "", v)
        elif k == "-device" and without == "ports":
            v = re.sub(r",bus=port\d+", "", v)
        elif k == "-cpu" and without == "all of its processor":
            v = "host"
        elif k == "-smp" and without == "processors to come" or k == "-m" and without == "memory to come":
            v = v.split(",")[0]
        elif k == "-vga" and without == "VirtIO screen":
            v = "std"
        elif k == "-device" and without == "order of starting":
            v = re.sub(r",bootindex=\d+", "", v)
        elif k == "-serial" and without == "nothing but told":
            v = f"file:{disk}.said"
        out += [k, v]
    return out


def in_qemu(it, iso):
    """The same disc and the same answers in QEMU alone, to know whose fault it is that its installer does not switch the machine off: written by
    hand, then with all that Oxhive gives it, and then without each piece."""
    title("the same in QEMU alone")
    print("    THE LINE: " + shlex.join(it.line), flush=True)
    cd = f"{it.work}/cd"
    os.makedirs(cd, exist_ok=True)
    cards.must("mount", "-o", "loop,ro", iso, cd)
    first = next(d for d, _, files in sorted(os.walk(cd)) if "initrd.gz" in files and "gtk" not in d and "xen" not in d)
    kernel = next(f for f in ("linux", "vmlinuz") if os.path.exists(f"{first}/{f}"))

    words = lambda text: [{" ": "spc", "=": "equal", "_": "shift-minus", ":": "shift-semicolon", "/": "slash", ".": "dot"}.get(c, f"shift-{c.lower()}" if c.isupper() else c) for c in text]

    def one(without):
        name = "alone-" + re.sub("[^a-z]+", "-", without)
        disk, picture, said = f"{it.work}/{name}.qcow2", f"{it.work}/screens/{it.name}-{name}", ""
        cards.must("qemu-img", "create", "-q", "-f", "qcow2", disk, "32G")
        line = ["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-display", "none", "-vga", "virtio",
                "-drive", f"file={disk},if=virtio", "-cdrom", iso, "-nic", "user,model=virtio-net-pci"] if without.startswith("everything") else by_hand(it.line, disk, without)
        by_disc = "disc" in without
        line += [] if by_disc else ["-kernel", f"{first}/{kernel}", "-initrd", f"{first}/initrd.gz", "-append", f"auto=true priority=critical url={HERE}/answers.cfg"]
        q = subprocess.Popen([*line, "-monitor", "stdio"],
                             stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
        try:
            for _ in range(50):
                try:
                    q.wait(30)
                    break
                except subprocess.TimeoutExpired:
                    q.stdin.write(f"screendump {picture}.ppm\n")
                    q.stdin.flush()
                    time.sleep(3)
                    i = Image.open(f"{picture}.ppm").convert("RGB")
                    i.save(f"{picture}.png")
                    said = "\n".join(w[0] for turn in read(i) for w in turn)
                    if by_disc and within(plain("preconfiguration file"), plain(said)):
                        for c in f"{HERE}/answers.cfg":
                            q.stdin.write(f"sendkey { {':': 'shift-semicolon', '/': 'slash', '.': 'dot'}.get(c, c)}\n")
                            q.stdin.flush()
                            time.sleep(0.3)
                        q.stdin.write("sendkey ret\n")
                        q.stdin.flush()
                    elif by_disc and within(plain("Automated install"), plain(said)):
                        # As it is done in Oxhive: its number, and then the key that takes it.
                        # The last one is told to write in the serial port what its kernel does until the end.
                        told = ["tab", *words(" console=ttyS0 console=tty0 sysrq_always_enabled ignore_loglevel initcall_debug")] if "told" in without else []
                        for key in ("4", *told, "ret"):
                            q.stdin.write(f"sendkey {key}\n")
                            q.stdin.flush()
                            time.sleep(0.3 if key in told else 4)
                    if within(plain("Select init system"), plain(said)):
                        q.stdin.write("sendkey ret\n")
                        q.stdin.flush()
                    # No other key: with one, what is stuck may go on.
                    if within(plain("Requesting system poweroff"), plain(said)):
                        if "told" in without:
                            time.sleep(60)
                            for key in "wt":
                                q.stdin.write(f"sendkey alt-sysrq-{key}\n")
                                q.stdin.flush()
                                time.sleep(20)
                        for key in ("nothing", "ret"):
                            time.sleep(90)
                            print(f"    WITHOUT {without}: 90 s after it says that it goes off, with {key} pressed, it is {'off' if q.poll() is not None else 'on'}", flush=True)
                            if q.poll() is None and key == "nothing":
                                q.stdin.write("sendkey ret\n")
                                q.stdin.flush()
                        break
            print(f"    WITHOUT {without}: {f'it ends by itself, {q.returncode}' if q.poll() is not None else 'it stays on'}. Its screen said: " + " / ".join(said.splitlines())[-150:], flush=True)
        except (OSError, ValueError) as e:
            print(f"    WITHOUT {without}: it is not known, {type(e).__name__} {e}", flush=True)
        finally:
            q.kill()
            q.wait()
            if "told" in without and (text := read_or(f"{disk}.said")):
                with open(f"{picture}.txt", "w") as f:
                    f.write(text)
                end = text.rfind("shutdown", 0, text.find("sysrq: Show Blocked") if "sysrq: Show Blocked" in text else None)
                print("    WHAT ITS KERNEL SAID AT THE END:\n" + text[max(0, end - 3000):end + 6000], flush=True)
            for f in (f"{picture}.ppm", disk, f"{disk}.said"):
                if os.path.exists(f):
                    os.remove(f)

    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        list(pool.map(one, ["everything, from its disc", *(f"{p}, from its disc" for p in ("nothing but told", *PIECES, "all of its processor", "processors to come", "serial port", "VirtIO screen", "order of starting", "what listens"))]))
    sh("umount", cd)


def starts_alone(it, times=3):
    """What was installed, started several times in QEMU alone, as Oxhive does it and with one thing less, to know what stops it. Somebody who
    answers at the port of SSH is a good start."""
    title("what was installed, in QEMU alone")
    line = its_line()
    print("    THE LINE: " + shlex.join(line) + "\n    ON: " + sh("sh", "-c", "grep -m1 'model name' /proc/cpuinfo; grep . /sys/module/kvm_*/parameters/npt /sys/module/kvm_*/parameters/ept 2>/dev/null"), flush=True)
    systems.off(it.api, ID)
    disk = f"{cards.MACHINES}/{ID}/disk-0.qcow2"

    def one(job):
        n, what = job
        mine, port = f"{it.work}/starts-{n}.qcow2", 24000 + n
        cards.must("qemu-img", "create", "-q", "-f", "qcow2", "-b", disk, "-F", "qcow2", mine)
        what, _, memory = what.partition(" with ")
        if what == "a plain machine":
            words = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "qemu64", "-m", "2048M", "-display", "none", "-drive", f"file={mine},if=virtio", "-netdev", "user,id=net0", "-device", "virtio-net-pci,netdev=net0"]
        else:
            words = by_hand(line, mine, "all of its processor" if what == "the processor of the node" else what)
        for i, w in enumerate(words):
            if words[i - 1] == "-netdev":
                words[i] = w + f",hostfwd=tcp:127.0.0.1:{port}-:22"
            elif words[i - 1] == "-cpu" and what.startswith("processor "):
                words[i] = what.split()[1]
            elif words[i - 1] == "-m" and memory:
                words[i] = memory
            elif words[i - 1] == "-smp" and what == "one processor":
                words[i] = "1"
        q = subprocess.Popen([*words, "-monitor", "stdio"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, text=True)
        good, began, said = False, time.monotonic(), ""
        while not good and time.monotonic() - began < 150 and q.poll() is None:
            time.sleep(3)
            try:
                with socket.create_connection(("127.0.0.1", port), 3) as s:
                    s.settimeout(5)
                    good = s.recv(4) == b"SSH-"
            except OSError:
                pass
        if not good and q.poll() is None:
            picture = f"{it.work}/screens/{it.name}-starts-{re.sub('[^a-z0-9]+', '-', what.lower())}-{n}"
            q.stdin.write(f"screendump {picture}.ppm\n")
            q.stdin.flush()
            time.sleep(3)
            i = Image.open(f"{picture}.ppm").convert("RGB")
            i.save(f"{picture}.png")
            os.remove(f"{picture}.ppm")
            said = " / ".join(w[0] for turn in read(i) for w in turn)[-160:]
        q.kill()
        q.wait()
        os.remove(mine)
        return job[1], good, said
    kinds = [k + m for k in ("as it is", "processor qemu64", "a plain machine") for m in ("", " with 2800M", " with 4096M")]
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        all = list(pool.map(one, enumerate([k for k in kinds for _ in range(times)])))
    for k in kinds:
        print(f"    STARTS, {k}: {sum(g for w, g, _ in all if w == k)} of {times}", *{s for w, g, s in all if w == k and s}, flush=True)


def cards_alone(it, iso):
    """What its disc shows with BIOS in QEMU alone with each video card, to know whose fault a black screen is."""
    title("its video card, in QEMU alone")
    for card in ("virtio-vga", "VGA"):
        q = subprocess.Popen(["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", str(it.memory), "-display", "none", "-vga", "none", "-device", card, "-cdrom", iso, "-monitor", "stdio"],
                             stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
        try:
            time.sleep(it.s.get("slow", 100))
            to = f"{it.work}/screens/{it.name}-qemu-alone-{card.lower()}"
            q.stdin.write(f"screendump {to}.ppm\n")
            q.stdin.flush()
            time.sleep(4)
            i = Image.open(f"{to}.ppm").convert("RGB")
            i.save(f"{to}.png")
            os.remove(f"{to}.ppm")
            print(f"    WITH {card}, {i.size}: " + " / ".join(w[0] for w in read(i)[1])[:300], flush=True)
        finally:
            q.kill()


def console(written, *before):
    """What a manual says to write, brought from the node so that it is not written letter by letter."""
    def go(me, it):
        command = it.named(written)
        me.steps(*before)
        for turn in range(3):
            me.do(f"={command}", "~2")
            me.look()
            me.keep("what is written")
            # The beginning may have gone up already, but something of it has to be there.
            if any(me.has(part) for part in re.findall(r"[^ ;]{9,}", command)):
                break
            print(f"    THE KEYS did not arrive, or were wiped, at turn {turn + 1}", flush=True)
            me.do("ctrl-u", "~10")
            if it.s.get("bare"):
                # In a desktop that was still starting, the terminal did not open.
                me.do("ctrl-alt-t", "~8")
        me.do("ret")
        me.follow([("remove the installation medium", ["ret"]), ("SQUASHFS error", ["~60", stuck])] if it.s.get("bare") else [], it.off, 3600)
    return go


def alone(*rules, seconds=5400):
    """It finds its answers, and only has to be told what it does not take from them."""
    return lambda me, it: me.follow(list(rules), it.off, seconds)


def omnios(me, it):
    after = f"/sbin/ipadm create-if vioif0; /sbin/ipadm create-addr -T dhcp vioif0/v4; sleep 9; echo nameserver $(/sbin/dhcpinfo DNSserv) >/etc/resolv.conf; cp /etc/nsswitch.dns /etc/nsswitch.conf; curl -so /tmp/a {HERE}/access; sh /tmp/a; svcadm enable ssh"
    me.steps(("Press return to start", "ret"), ("keyboard layout", "ret"), ("Find disks", "ret"), ("Select disks for installation", "spc", "ret"), ("ZFS Root Pool", "ret"),
             ("hostname", *["backspace"] * 12, f"={HOST}", "ret"), seconds=420)
    me.follow([("Select a continent", ["ret"]), (["UTC"], ["ret"], 3)], lambda: (me.look(), me.has("Installation Complete"))[1], 2400, 120)
    me.steps(("Installation Complete", "ret"), ("for post-install ops", "s", "~3", "ret", "~3", "=rm -f /mnt/etc/svc/profile/site/nossh.xml", "ret", f"=echo '{after}' >/mnt/.initialboot", "ret", "=cat /mnt/.initialboot; exit", "ret"), ("Configure the installed", "h", "~2", "ret"))
    if not wait(it.off, 90):
        it.api.said("POST", f"/vms/{ID}/power/stop")


def leap(me, it):
    """Its installer takes the address of the answers from the line of its kernel, where the menu of its start puts whatever is in a variable."""
    me.steps(("Check Installation Medium", "c", "~3", f"=set extra_cmdline=inst.auto={HERE}/answers.cfg", "ret", "~1", "=export extra_cmdline", "ret", "~1"), seconds=120)
    me.keep("what is told to it")
    # With BIOS the first one of the menu is the disk.
    me.do("esc", "~2", *["down"] * it.bios, "ret")
    me.follow([], it.there, 3600)


def yes(me):
    """In the questions of FreeDOS, one line up from No if that is the one that is lit, in yellow."""
    at, i = me.where("Yes"), me.screen().convert("RGB")
    lit = at and any(r > 200 and g > 200 and b < 120 for r, g, b in i.crop((0, int(at[1]) - 3, i.width, int(at[1]) + 4)).getdata())
    me.do(*[] if lit else ["up", "~1"], "ret")


def says(me, text):
    return lambda: me.has(text)


def fedora(me, it):
    """Its installer only has questions in a window. There is nothing that says it to a live disc by itself."""
    me.follow([("Erase data and install", ["@Erase data and install"], 3), ("Not now", ["@Install Fedora", "~20"], 3), ("Install Fedora", ["@Install Fedora", "~20"], 3), ("Next", ["@Next"], 12)], says(me, "Successfully installed"), 3600, 120)
    me.keep("ended")
    it.api.said("POST", f"/vms/{ID}/power/stop")


def fedora_first(me, it):
    """Its first start asks who is going to use it. It is told not to say where it is, nor to send reports."""
    done = []
    me.follow([("Automatic Problem Reporting", ["!0.696,0.434", "~1", "!0.696,0.583", "~1", "@Next"]), ("We need a few details", ["=trial", "~2", "!0.861,0.069"]),
               (["Confirm", "Password"], ["!0.4,0.443", f"={it.secret}", "!0.4,0.625", f"={it.secret}", "~3", "!0.861,0.069"]),
               ("search for a nearby city", ["=London", "~5", "down", "~1", "ret", "~3", "!0.861,0.069"], 2),
               ("Start Using Fedora", ["@Start Using Fedora", "~30", done.append]), ("Start Setup", ["@Start Setup"]), ("Next", ["@Next"], 8)], lambda: done, 600, 60)
    me.keep("its first desktop")
    me.look()
    for words in ("Skip", "No Thanks"):
        if me.has(words):
            me.do(f"@{words}", "~3")
            break
    # It begins with all its windows in view, where the key that opens them closes them.
    me.do("esc", "~2", "esc", "~2")


def ghostbsd(me, it):
    """Its installer only has questions in a window, always in the corner, whatever the size of the screen."""
    at = lambda x, y: lambda me: me.click(x, y)
    me.follow([("Install GhostBSD", ["@@Install", "~20"], 2), ("ZFS Configuration", [at(279, 150), "~3", at(740, 505)]),
               ("User Admin Setup", [at(404, 178), "=trial", at(404, 224), "ctrl-a", "=trial", at(404, 316), f"={it.secret}", at(404, 362), f"={it.secret}", "~2", at(740, 505)]), ("Next", ["@Next"], 10)], says(me, "Installation Completed"), 3600, 120)
    me.keep("ended")
    it.api.said("POST", f"/vms/{ID}/power/stop")


def ghostbsd_first(me, it):
    me.follow([("Next", ["@Next"], 10)], says(me, "trial"), 420, 60)
    time.sleep(5)
    me.keep("who comes in")
    login(it)


def freedos(me, it):
    """It makes the partitions, starts again, and goes on. In each question the first answer is to go on."""
    me.follow([("Install to harddisk", ["i", "~1", "ret"], 3), ("preferred language", ["ret"], 3), ("Do you want to proceed", [yes], 3), ("does not appear to be partitioned", [yes]), ("reboot", [yes]), ("does not appear to be formatted", [yes]),
               ("Press a key", ["ret"], 3), ("keyboard layout", ["ret"], 2), ("What FreeDOS packages", ["ret"]), ("Do you want to install now", [yes], 2)], says(me, "installation of FreeDOS 1.4 is now complete"), 2400, 120)
    me.keep("ended")
    it.api.said("POST", f"/vms/{ID}/power/stop")


# For the pointer and the size, what a desktop shows when its clock or its menu are pressed: where, as a part of the width and the height, and what is read then.
MONTH = calendar.month_name[time.gmtime().tm_mon]
GNOME = {"in": ["ret", "~2"], "terminal": ["meta_l", "~4", "=terminal", "~4", "ret"], "places": [[0.5, 0.012, MONTH]]}

LINUX = {"family": "linux", "agent": None, "signed": False}
APT = "DEBIAN_FRONTEND=noninteractive apt-get install -qy qemu-guest-agent && systemctl start qemu-guest-agent"
# For each: its disc; how it is answered; the file that it looks for by itself in a disk, its name and the label of that disk; what the node gives it when
# it asks; and what is there to know of it. What is not said here is as the page proposes it for a Linux or a BSD.
SYSTEMS = {
    "ubuntu-desktop": LINUX | {"disc": "ubuntu-desktop", "own": ("CIDATA", {"user-data": AUTOINSTALL, "meta-data": ""}), "go": alone(("Continue with autoinstall", ["=yes", "ret"]), ("Review your choices", ["!0.809,0.895"], 3)), "desktop": GNOME, "agent": APT, "signed": True},
    "fedora-desktop": LINUX | {"offs": 10, "disc": "fedora-desktop", "go": fedora, "first": fedora_first, "desktop": GNOME, "agent": "dnf install -y qemu-guest-agent && systemctl start qemu-guest-agent", "signed": True},
    "mint": LINUX | {"needs": "DEBIAN_FRONTEND=noninteractive apt-get install -qy spice-vdagent", "disc": "mint", "go": console(f"wget -qO /tmp/x {HERE}/go;sh /tmp/x", ("compatibility mode", "ret"), ("Install Linux Mint", "~10", "ctrl-alt-t", "~6")), "script": MINT, "bare": True, "desktop": {"in": [], "terminal": ["ctrl-alt-t"], "places": [[0.012, 0.985, "All Applications"], [0.012, 0.985, "All Applications"]], "asks": True}, "agent": APT, "signed": True},
    "freebsd": {"disc": "freebsd-disc", "family": "freebsd", "go": console(f"dhclient vtnet0;cp /etc/resolv.conf /tmp/names;fetch -o /tmp/x {HERE}/answers.cfg;bsdinstall script /tmp/x;fetch -qo - {HERE}/end;poweroff", ("begin an installation", "s", "~4")), "answers": FREEBSD, "agent": "env ASSUME_ALWAYS_YES=yes pkg install qemu-guest-agent && sysrc qemu_guest_agent_enable=YES && service qemu-guest-agent start"},
    "openbsd": {"disc": "openbsd", "family": "openbsd", "go": alone(("(A)utoinstall", ["=a", "ret"]), ("Response file location", [f"={HERE}/install.conf", "ret"])), "answers": OPENBSD, "comes": True},  # Its qemu-ga only speaks by an ISA serial port, and here the guest agent has a VirtIO one.
    # The line that is lit is not always read, so each menu is known by another one.
    "netbsd": {"bios_card": "standard", "disc": "netbsd", "family": "netbsd", "script": NETBSD, "go": alone(
        ("Installation auf Deutsch", ["a", "ret"]), ("Keyboard type", ["ret"]), ("full backup", ["b", "ret"]), ("Available disks", ["a", "ret"]), ("partitioning scheme", ["a", "ret"]), ("correct geometry", ["a", "ret"]), ("Use default partition sizes", ["b", "ret"]), ("Clone external partition", ["x", "ret"]),
        ("last chance", ["b", "ret"]), ("serial port com1", ["x", "ret"]), ("Installation without X11", ["b", "ret"]), ("Skip set group", ["a", "ret"]), ("extraction of the selected sets", ["ret"]), ("New password", ["ret"], 4), ("not critical and installation", ["ret", "~4"], 9), ("The installation of NetBSD-11.1 is now complete", ["ret"], 2), ("Hit enter to continue", ["ret"], 6), ("Enable raidframe", ["x", "ret"]),
        (["Utility menu", "Upgrade NetBSD on a hard disk"], ["a", "ret"]), ("Halt the system", ["a", "ret", "~3", f"=dhcpcd -w vioif0;ftp -o /tmp/x {HERE}/go;sh /tmp/x", "ret"]), (["Utility menu", "Upgrade NetBSD on a hard disk"], ["e", "ret"]))},
    "ghostbsd": {"bios_card": "standard", "slow": 270, "disc": "ghostbsd", "family": "freebsd", "go": ghostbsd, "first": ghostbsd_first, "desktop": {"in": [], "terminal": ["ctrl-alt-t", "~8", "=0"], "places": [[0.04, 0.985, "Terminal Emulator"]], "fixed": True}, "agent": "env ASSUME_ALWAYS_YES=yes pkg install qemu-guest-agent && sysrc qemu_guest_agent_enable=YES && service qemu-guest-agent start"},  # A FreeBSD draws in the screen that the firmware leaves, and has no driver to change its size.
    "omnios": {"disc": "omnios", "family": "illumos", "go": omnios},
    "freedos": {"disc": "freedos", "family": "dos", "go": freedos},
    "debian": LINUX | {"disc": "debian-installer", "go": d_i, "answers": PRESEED, "mirror": ("deb.debian.org", "/debian"), "tasks": "standard, ssh-server", "agent": APT, "signed": True},
    "ubuntu-server": LINUX | {"disc": "ubuntu-server", "own": ("CIDATA", {"user-data": AUTOINSTALL, "meta-data": ""}), "go": alone(("Continue with autoinstall", ["=yes", "ret"])), "agent": APT, "signed": True},
    "alma": LINUX | {"disc": "alma-installer", "own": ("OEMDRV", {"ks.cfg": KICKSTART}), "go": alone(), "agent": "dnf install -y qemu-guest-agent && systemctl start qemu-guest-agent", "signed": True},
    "leap": LINUX | {"disc": "leap-installer", "go": leap, "answers": AGAMA, "comes": True, "agent": "zypper -n install qemu-guest-agent && systemctl start qemu-guest-agent", "signed": True},
    "kali": LINUX | {"disc": "kali", "go": d_i, "answers": PRESEED, "mirror": ("http.kali.org", "/kali"), "tasks": "standard, desktop-xfce", "desktop": {"who": "Enter your password", "in": ["=trial", "tab"], "terminal": ["ctrl-alt-t"], "places": [[0.012, 0.015, "Favorites"]]}, "agent": APT},
    "devuan": LINUX | {"disc": "devuan", "go": d_i, "answers": PRESEED, "mirror": ("deb.devuan.org", "/merged"), "tasks": "standard, ssh-server", "agent": APT.replace("systemctl start qemu-guest-agent", "service qemu-guest-agent start")},
    "alpine": LINUX | {"disc": "alpine", "script": ALPINE, "go": console(f"ifconfig eth0 up;udhcpc -i eth0;wget -qO /tmp/x {HERE}/go;sh /tmp/x", ("localhost login", "=root", "ret", "~4")), "agent": "sed -i '/community/s/^#//' /etc/apk/repositories && apk add -U qemu-guest-agent && rc-update add qemu-guest-agent && rc-service qemu-guest-agent start"},
    "void": LINUX | {"disc": "void", "script": VOID, "go": console(f"xbps-fetch -o /tmp/x {HERE}/go;sh /tmp/x", ("login:", "=root", "ret"), ("Password:", "=voidlinux", "ret", "~4")), "agent": "xbps-install -y qemu-ga && ln -s /etc/sv/qemu-ga /var/service/"},
    "slackware": LINUX | {"disc": "slackware", "script": SLACKWARE, "carried": True, "go": console("mount /dev/vdb /floppy;sh /floppy/go", ("Enter 1 to select", "ret"), ("slackware login", "=root", "ret", "~4"))},
    "nixos": LINUX | {"disc": "nixos", "script": NIXOS, "go": console(f"curl -so /tmp/x {HERE}/go;sudo sh /tmp/x", ("nixos@nixos", "~8")), "agent": "sed -i 's/^}$/  services.qemuGuest.enable = true;\\n}/' /etc/nixos/configuration.nix && nixos-rebuild switch && systemctl start qemu-guest-agent"},
    "arch": LINUX | {"disc": "arch-installer", "script": ARCH, "go": console(f"curl -so /tmp/x {HERE}/go;sh /tmp/x", ("root@archiso", "~8")), "agent": "pacman -Sy --noconfirm qemu-guest-agent && systemctl start qemu-guest-agent"},
}
# Those of 32 bits are answered as those of 64.
SYSTEMS |= {f"{n}-32": SYSTEMS[n] | {"disc": f"{n}-32", "signed": False} for n in ("debian", "alpine", "freebsd", "openbsd", "netbsd")}
SYSTEMS["freebsd-32"]["answers"] = FREEBSD_32
# How each one is called in the table of what is recommended.
OTHER_NAMES = {"mint": "linux-mint", "omnios": "illumos", "alma": "almalinux", "leap": "opensuse"}
for name in SYSTEMS:
    SYSTEMS[name] = SYSTEMS[name] | {"os": OTHER_NAMES.get(name, name)}
# Around what is written in a console: it brings the way in, tells how it went, and switches the machine off if all went well.
AROUND = """U=WEB
get() { curl -sfo $2 $U/$1 || wget -qO $2 $U/$1 || xbps-fetch -o $2 $U/$1 || ftp -o $2 $U/$1 || cp ${0%/*}/$1 $2; }
get access /tmp/access 2>/dev/null
get part /tmp/part 2>/dev/null
T=cat; command -v tee >/dev/null && T="tee /tmp/said"
{ sh /tmp/part 2>&1; echo $? >/tmp/ended; } | $T
curl -s --data-binary @/tmp/said $U/install || wget -qO- --post-file=/tmp/said $U/install
[ "$(cat /tmp/ended)" = 0 ] && { sync; AFTER; }
"""

FAMILY = {
    "linux": {"disk": "grep -lx disk1 /sys/block/*/serial", "use": "d=/dev/$(basename $(dirname $(grep -lx disk1 /sys/block/*/serial))); mkfs.ext4 -q $d && mkdir -p /srv/more && mount $d /srv/more && echo kept >/srv/more/a && sync && umount /srv/more && mount $d /srv/more && cat /srv/more/a; umount /srv/more",
              "net": "curl -sIo /dev/null https://www.kernel.org/ || wget -qO /dev/null https://www.kernel.org/ || bash -c 'exec 3<>/dev/tcp/www.kernel.org/443'"},
    "freebsd": {"disk": "ls /dev/vtbd1", "use": "newfs -U /dev/vtbd1 >/dev/null && mkdir -p /more && mount /dev/vtbd1 /more && echo kept >/more/a && umount /more && mount /dev/vtbd1 /more && cat /more/a; umount /more", "net": "fetch -qo /dev/null https://www.freebsd.org/"},
    "openbsd": {"disk": "sysctl -n hw.disknames | grep sd1", "use": "printf 'a a\\n\\n\\n\\nw\\nq\\n' | disklabel -E sd1 >/dev/null; newfs sd1a >/dev/null && mkdir -p /more && mount /dev/sd1a /more && echo kept >/more/a && umount /more && mount /dev/sd1a /more && cat /more/a; umount /more", "net": "ftp -Vo /dev/null https://www.openbsd.org/"},
    "netbsd": {"disk": "sysctl -n hw.disknames | grep ld1", "use": "newfs -I /dev/rld1d >/dev/null && mkdir -p /more && mount /dev/ld1d /more && echo kept >/more/a && umount /more && mount /dev/ld1d /more && cat /more/a; umount /more", "net": "ftp -Vo /dev/null http://www.netbsd.org/"},
    "illumos": {"disk": "test $(diskinfo -H | wc -l) -gt 1", "use": "d=$(diskinfo -H | awk '{print $2}' | grep -v $(zpool status rpool | awk '/c[0-9]+t/ {sub(/s[0-9]$/, \"\", $1); print $1}') | head -1); zpool create -f more $d && echo kept >/more/a && zpool export more && zpool import more && cat /more/a; zpool destroy more", "net": "curl -sIo /dev/null https://omnios.org/"},
}


class It:
    """The machine and what is known of its system."""

    def __init__(self, api, name, work, bios, memory):
        self.api, self.name, self.work, self.bios, self.s = api, name, work, bios, SYSTEMS[name]
        self.stays_on, self.model = False, None
        self.advised = next(r for r in api.call("GET", "/systems")[1] if r["id"] == self.s["os"])
        self.bios = bios = bios or self.advised["firmware"] == "bios"
        self.memory = memory or self.advised["memory_mib"]
        self.key, self.secret = f"{work}/key", "a" + secrets.token_hex(5)
        cards.must("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "trial", "-f", self.key)
        with open(self.key + ".pub") as f:
            self.public = f.read().strip()
        self.hash = subprocess.run(["openssl", "passwd", "-6", "-stdin"], input=self.secret, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
        self.inside = Inside(PORT, self.key)
        self.inside.a[-1] = "root@127.0.0.1"
        self.web = Web(WEB, f"{work}/screens")
        self.me = Person(api, ID, f"{work}/screens", name + ("-bios" if bios else ""))
        self.family = FAMILY.get(self.s["family"], {})

    def ssh(self, command, seconds=60):
        try:
            return self.inside(f"sh -c {shlex.quote('PATH=$PATH:/sbin:/usr/sbin; ' + command)}", seconds)
        except subprocess.TimeoutExpired:
            return 255, "it did not answer in time"

    def why(self):
        """What the program with which somebody goes in says of each step."""
        try:
            r = subprocess.run([a for a in self.inside.a if a != "-q"] + ["-v", "true"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60)
            return "\n".join(r.stdout.splitlines()[-25:])
        except subprocess.TimeoutExpired as e:
            return f"nothing in a minute: {e.stdout}"

    def halted(self, me):
        """Its installer ends, and the machine stays on: whoever is there cuts its power."""
        print("    IT DOES NOT SWITCH ITSELF OFF", flush=True)
        self.stays_on, self.line = True, its_line()
        pid = next(n for n in filter(str.isdigit, os.listdir("/proc")) if (its := read_or(f"/proc/{n}/cmdline")) and its.split("\0")[:-1] == self.line)
        for thread in sorted(os.listdir(f"/proc/{pid}/task")):
            print("    A THREAD:", *(read_or(f"/proc/{pid}/task/{thread}/{f}").strip() for f in ("comm", "wchan")), *read_or(f"/proc/{pid}/task/{thread}/stat").rsplit(")", 1)[-1].split()[11:13], flush=True)
        me.do("ret")
        print("    WITH A KEY it is", "off" if wait(lambda: self.api.vm(ID)["status"] == "stopped", 60) else "still on", flush=True)
        me.api.said("POST", f"/vms/{ID}/power/stop")

    def off(self):
        return self.api.vm(ID).get("status") == "stopped" or self.s.get("comes") and self.ssh("true")[0] == 0

    def named(self, text):
        """With the name that its system gives to the card that it has."""
        free, net = CARDS.get(self.model, ("vtnet0", "vioif0"))
        return text.replace("vtnet0", free).replace("vioif0", "e1000g0" if self.name == "omnios" and self.model else net)

    def filled(self, text):
        host, folder = self.s.get("mirror", ("", ""))
        known = {"KEY": self.public, "HASH": self.hash, "SECRET": self.secret, "WEB": HERE, "MIRROR": host, "FOLDER": folder, "TASKS": self.s.get("tasks", ""), "HOST": HOST}
        return re.sub(rf"(?<![A-Z_])({'|'.join(known)})(?![A-Z_])", lambda m: known[m[1]], self.named(text))

    def there(self, seconds=420):
        return wait(lambda: self.ssh("true", 20)[0] == 0, seconds)

    def slow_names(self):
        """Its ssh looks for the name of whoever comes before it says a word, and that may take longer than others wait."""
        self.inside.a = [a.replace("ConnectTimeout=5", "ConnectTimeout=90") for a in self.inside.a]
        start = time.time()
        if not wait(lambda: self.ssh("true", 100)[0] == 0, 300):
            return
        print(f"    WHO WAITS goes in, after {time.time() - start:.0f} s", flush=True)
        self.ssh("echo UseDNS no >>/etc/ssh/sshd_config; service sshd restart", 100)
        self.inside.a = [a.replace("ConnectTimeout=90", "ConnectTimeout=5") for a in self.inside.a]
        start = time.time()
        print("    WITHOUT that:", self.ssh("true")[0], f"{time.time() - start:.1f} s", flush=True)


def small_disk(it, label, files):
    """What an installer looks for by itself in any disk with that label. In place of the empty one that Oxhive made, with its same owner."""
    at, raw = f"{it.work}/answers", f"{it.work}/answers.raw"
    os.makedirs(at, exist_ok=True)
    for name, body in files.items():
        with open(f"{at}/{name}", "w") as f:
            f.write(it.filled(body))
    cards.must("truncate", "-s", "1G", raw)
    cards.must("mkfs.vfat", "-F", "32", "-n", label, raw)
    cards.must("mcopy", "-i", raw, *(f"{at}/{n}" for n in files), "::/")
    cards.must("qemu-img", "convert", "-O", "qcow2", raw, f"{it.work}/answers.qcow2")
    with open(f"{it.work}/answers.qcow2", "rb") as a, open(f"{cards.MACHINES}/{ID}/disk-1.qcow2", "r+b") as b:
        b.truncate(0)
        while part := a.read(1 << 20):
            b.write(part)


# Its FDNET puts in the driver of a card that is not there (NE2000), unless this file is beside it.
OWN_DRIVER = "@echo off\r\n"
NET = "@echo off\r\nset MTCPCFG=C:\\MTCP.CFG\r\nc:\\rtspkt.com 0x60\r\nc:\\dhcp.exe\r\n"


def carried_in(it, iso):
    """FreeDOS does not install a driver by itself: those of its own disc are put in its drive C:, as somebody would from a floppy."""
    at, raw, disk = f"{it.work}/net", f"{it.work}/net.raw", f"{cards.MACHINES}/{ID}/disk-0.qcow2"
    os.makedirs(f"{at}/disc")
    cards.must("mount", "-o", "loop,ro", iso, f"{at}/disc")
    print("    IN ITS DISC:", *sorted(os.listdir(f"{at}/disc/packages/net")), flush=True)
    for package, file in (("crynwr", "DRIVERS/CRYNWR/RTSPKT.COM"), ("fdnet", "NET/FDNET/DHCP.EXE")):
        cards.must("unzip", "-qoj", f"{at}/disc/packages/net/{package}.zip", file, "-d", at)
    cards.must("umount", f"{at}/disc")
    for name, body in (("NET.BAT", NET), ("FDNETPD.BAT", OWN_DRIVER), ("MTCP.CFG", "PACKETINT 0x60\r\nHOSTNAME TRIAL\r\n")):
        with open(f"{at}/{name}", "w", newline="") as f:
            f.write(body)
    cards.must("qemu-img", "convert", "-O", "raw", disk, raw)
    start = json.loads(subprocess.run(["sfdisk", "-J", raw], stdout=subprocess.PIPE, text=True, check=True).stdout)["partitiontable"]["partitions"][0]["start"]
    cards.must("mcopy", "-o", "-i", f"{raw}@@{start * 512}", *(f"{at}/{n}" for n in ("RTSPKT.COM", "DHCP.EXE", "NET.BAT", "MTCP.CFG")), "::/")
    all = subprocess.run(["mdir", "-/", "-b", "-i", f"{raw}@@{start * 512}", "::/"], stdout=subprocess.PIPE, text=True, check=True).stdout.split("\n")
    beside = [f.strip().rpartition("/")[0] for f in all if f.strip().upper().endswith("/FDNET/DHCP.EXE")]
    print("    ITS FDNET is in", beside, flush=True)
    for folder in beside:
        cards.must("mcopy", "-o", "-i", f"{raw}@@{start * 512}", f"{at}/FDNETPD.BAT", f"{folder}/")
    cards.must("qemu-img", "convert", "-O", "qcow2", raw, f"{raw}.qcow2")
    with open(f"{raw}.qcow2", "rb") as a, open(disk, "r+b") as b:
        b.truncate(0)
        shutil.copyfileobj(a, b)
    os.remove(raw)


def make(it, local):
    """As ui/create.js proposes it, with a port to go in by."""
    title("the machine")
    s, api = it.s, it.api
    settings = {"name": it.name, "os": s["os"], "iso": local, "boot": "disk", "memory_mib": it.memory} | ({"firmware": "bios"} if it.bios else {})
    disks = [{"size_gib": it.advised["disk_gib"]}]
    settings["networks"] = [{"mode": "user", "slot": 0, "forwards": [{"host": PORT, "guest": 22}]} | ({"model": it.model} if it.model else {})]
    script = "script" in s and AROUND.replace("AFTER", "true" if s.get("bare") else "poweroff || halt -p")
    own = s.get("own") or s.get("carried") and ("TRIAL", {"go": script, "part": s["script"], "access": ACCESS})
    if own:
        disks.append({"size_gib": 1, "bus": "virtio"})
    api.do("POST", "/vms", {"id": ID, "settings": settings, "disks": disks})
    print("   ", json.dumps(api.vm(ID)["settings"]))
    if it.advised.get("bits") == 32:
        said = api.call("POST", "/vms", {"settings": {"name": "wrong", "os": s["os"], "firmware": "uefi"}})
        check(said[0] == 400 and "only with BIOS" in str(said[1]), "one of 32 bits is not made with UEFI", said)
    disc = next(d for d in api.call("GET", "/isos")[1] if d["name"] == local)
    print("    ITS DISC says:", {k: disc.get(k) for k in ("arch", "firmware")}, flush=True)
    check(not disc.get("firmware") or api.vm(ID)["settings"]["firmware"] in disc["firmware"], "its disc starts with that firmware")
    it.web.pages |= {"access": it.filled(ACCESS), "open": it.filled(OPEN)}
    if own:
        small_disk(it, *own)
    if script:
        it.web.pages |= {"go": it.filled(script), "part": it.filled(s["script"])}
    if "answers" in s:
        it.web.pages |= {n: it.filled(s["answers"]) for n in ("answers.cfg", "install.conf")}
    return bool(own)


def newest_nixos():
    """Its name without a version leads to another folder, where its sum is."""
    with urllib.request.urlopen(urllib.request.Request("/".join(systems.DISCS["nixos"][:2]).replace("//l", "/l"), method="HEAD"), timeout=60) as a:
        folder, name = a.geturl().rsplit("/", 1)
    return folder + "/", name


def install(it):
    api, me = it.api, it.me
    title("its disc")
    if it.s["disc"] == "nixos":
        systems.DISCS["nixos"] = newest_nixos()
    local = systems.bring(api, it.name, *systems.DISCS[it.s["disc"]])
    second = make(it, local)
    if it.bios and "bios_card" in it.s:
        cards_alone(it, f"/var/lib/oxhive/iso/{local}")
    title("the installer")
    began = time.monotonic()
    api.turn(ID, "start")
    it.s["go"](me, it)
    print(f"    MINUTES to install: {(time.monotonic() - began) / 60:.1f}", flush=True)
    if api.vm(ID)["status"] != "stopped" and it.s.get("comes"):
        # It answers before its first start is over, and in the middle of it OpenBSD does not go off.
        try:
            me.until("login:", seconds=240)
        except Lost as e:
            print("    its first start does not end:", str(e)[:300])
    me.keep("installed")
    if api.vm(ID)["status"] != "stopped":
        systems.off(api, ID)
    title("without its disc")
    if it.s["family"] == "dos":
        carried_in(it, f"/var/lib/oxhive/iso/{local}")
    if it.stays_on and it.bios:
        in_qemu(it, f"/var/lib/oxhive/iso/{local}")
        # The session may have ended in so many hours.
        api.login()
    api.do("PUT", f"/vms/{ID}/disc", {"iso": None})
    if second:
        api.do("POST", f"/vms/{ID}/disks/1/detach", {"sure": False})
        api.do("DELETE", f"/vms/{ID}/detached/1")
    api.do("DELETE", f"/isos/{local}")
    began = time.monotonic()
    api.turn(ID, "start")
    if it.s.get("desktop"):
        into(it)
    if it.s["family"] == "dos":
        return dos(it)
    good = it.there()
    me.look()
    me.keep("started")
    if not check(good, f"it starts from its disk and somebody goes in, {time.monotonic() - began:.0f} s after it was switched on"):
        print("   ", me.said()[:1500], "\n    WHO COMES IS TOLD:", it.why())
        if it.advised.get("bits") == 32:
            starts_alone(it)
        raise SystemExit("nobody can go in")
    print("   ", it.ssh("uname -a; cat /etc/os-release 2>/dev/null | head -4; df -h / 2>/dev/null")[1])


def dos(it):
    """Nobody goes in by the network: what is written and read is seen on its screen."""
    api, me = it.api, it.me
    title("used by its keyboard")
    me.until("Welcome to the FreeDOS 1.4 operating system", seconds=400)
    me.do("=echo kept by the trial>c:\\kept.txt", "ret", "~2")
    def kept(when):
        me.do("=cls", "ret", "=type c:\\kept.txt", "ret", "~2")
        me.look()
        me.keep(when)
        check(me.has("kept by the trial"), "what was written is read,", when, me.said()[:200])
    def net(when):
        me.do("=cls", "ret", "=c:\\net", "ret")
        check(wait(lambda: (me.look(), me.has("10.0.2.15"))[1], 90), "its network gives it an address", when, me.said()[:600])
        me.keep("network " + when)
    kept("at first")
    net("at first")
    check(api.said("POST", f"/vms/{ID}/snapshots", {"name": "trial"})[0] == "ok", "a snapshot is made while it runs")
    me.do("=del c:\\kept.txt", "ret", "~3")
    api.said("POST", f"/vms/{ID}/power/stop")
    check(api.said("POST", f"/vms/{ID}/snapshots/trial/rollback")[0] == "ok", "it is taken back to it")
    api.turn(ID, "start")
    me.until("Welcome to the FreeDOS 1.4 operating system", seconds=400)
    kept("after going back")
    net("after going back")
    said = api.said("POST", f"/vms/{ID}/power/suspend")
    time.sleep(20)
    check(said[0] == "ok" and api.said("POST", f"/vms/{ID}/power/start")[0] == "ok", "it is suspended and goes on")
    kept("after being suspended")
    net("after being suspended")
    said = api.said("POST", f"/vms/{ID}/backups", {})
    b = max((b for b in api.call("GET", "/backups")[1]["items"] if b["vm"] == ID), key=lambda b: b["created"])
    had = {v["id"] for v in api.call("GET", "/vms")[1]}
    check(said[0] == "ok" and api.said("POST", f"/backups/{b['id']}/restore", {"locations": []})[0] == "ok", "it is backed up, and another is made from it")
    new = {v["id"] for v in api.call("GET", "/vms")[1]} - had
    print("    OFF from the page:", api.said("POST", f"/vms/{ID}/power/shutdown"), wait(lambda: api.vm(ID)["status"] == "stopped", 30))
    me.do("=shutdown", "ret")
    if not check(wait(lambda: api.vm(ID)["status"] == "stopped", 30), "its own order switches it off"):
        me.keep("not off")
        api.said("POST", f"/vms/{ID}/power/stop")
    for other in new:
        api.turn(other, "start")
        it.me = me = Person(api, other, me.folder, me.name + "-restored")
        me.until("Welcome to the FreeDOS 1.4 operating system", seconds=400)
        kept("in the machine made from the backup")
        net("in the machine made from the backup")
        api.said("POST", f"/vms/{other}/power/stop")


def into(it):
    """The first time in a desktop: whoever installed it logs in with the keyboard, and opens its door with its terminal."""
    me, d = it.me, it.s["desktop"]
    if "first" in it.s:
        it.s["first"](me, it)
    else:
        me.until(d.get("who", "trial"), seconds=420)
        time.sleep(5)
        me.keep("who comes in")
        login(it)
    me.do(*d["terminal"], "~8")
    me.keep("its terminal")
    if it.ssh("true", 20)[0] == 0:
        return me.do("=exit", "ret")
    me.do(f"=curl -so /tmp/x {HERE}/open||wget -qO /tmp/x {HERE}/open||fetch -qo /tmp/x {HERE}/open;echo {it.secret}|sudo -S sh /tmp/x", "ret")
    check(wait(lambda: "end" in it.web.asked, 300), "what is written in its terminal is done")
    if it.name == "ghostbsd":
        it.slow_names()
    me.keep("after its terminal")
    me.do("=exit", "ret")


def login(it):
    me = it.me
    me.do(*it.s["desktop"]["in"], f"={it.secret}", "ret", "~25")
    me.keep("its desktop")


def desktop(it):
    """Through the page, in a browser: the size of its window, and where the mouse lands."""
    title("its desktop, in a browser")
    if "needs" in it.s:
        check(it.ssh(it.s["needs"], 600)[0] == 0, "what its screen needs is installed:", it.s["needs"].split()[-1])
        it.ssh("(sleep 1; reboot) >/dev/null 2>&1 &")
        time.sleep(20)
        it.me.until(it.s["desktop"].get("who", "trial"), seconds=240)
        time.sleep(5)
        login(it)
    d, here = it.s["desktop"], os.path.dirname(os.path.realpath(__file__))
    r = subprocess.run(["node", f"{here}/installs.mjs"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=600,
                       env=os.environ | {"PASSWORD": t.password(), "VM": str(ID), "SHOTS": f"{it.work}/screens", "NAME": it.name, "SSH": json.dumps(it.inside.a), "PLACES": json.dumps([p[:2] for p in d["places"]])})
    print(r.stdout)
    for line in r.stdout.splitlines():
        if line.startswith("SIZE "):
            v = json.loads(line[5:])
            if d.get("fixed"):
                print("    its screen stays as it is", v)
                continue
            check(abs(v["screen"][0] - v["place"][0]) < 24 and abs(v["screen"][1] - v["place"][1]) < 24, "its screen has the size of the window", v)
        elif line.startswith("PLACE "):
            v = json.loads(line[6:])
            if v["inside"]:
                check(max(abs(a - b) for a, b in zip(v["inside"], v["pressed"])) <= 3, "the mouse is where it was pressed", v)
            words = "".join(w[0] for turn in read(Image.open(f"{it.work}/screens/{v['shot']}")) for w in turn)
            want = d["places"][v["n"]][2]
            check(plain(want) in plain(words), f"what is there opens: {want}", v)
    check(r.returncode == 0, "the page does it")


def disk(it):
    title("a disk, while it runs")
    api, there = it.api, lambda: it.ssh(it.family["disk"])[0] == 0
    api.do("POST", f"/vms/{ID}/disks", {"size_gib": 2, "bus": "virtio"})
    now = wait(there, 30)
    print(f"    NEW DISK: {'there at once' if now else 'its system does not see it while it runs'}; the page says {json.dumps(api.vm(ID).get('unsettled'))}", flush=True)
    if not now:
        systems.off(api, ID)
        api.turn(ID, "start")
        check(it.there() and wait(there, 30), "the new disk is there from its next start")
    code, text = it.ssh(it.family["use"], 120)
    check(text.endswith("kept"), "it is used, and what is written stays", code, text[-600:])
    said = api.said("POST", f"/vms/{ID}/disks/1/detach", {"sure": False})
    gone = said[0] == "ok" and wait(lambda: not there(), 30)
    print(f"    TAKEN OUT while it runs: {bool(gone)} {said}")
    if said[0] != "ok":
        systems.off(api, ID)
        said = api.said("POST", f"/vms/{ID}/disks/1/detach", {"sure": False})
        api.turn(ID, "start")
        check(said[0] == "ok" and it.there() and not there(), "it is taken out with the machine off", said)
    api.do("DELETE", f"/vms/{ID}/detached/1")


def suspend(it):
    title("suspended")
    it.ssh("nohup sleep 9999 </dev/null >/dev/null 2>&1 &")
    said = it.api.said("POST", f"/vms/{ID}/power/suspend")
    if not check(said[0] == "ok" and it.api.vm(ID).get("suspended"), "it is suspended", said):
        return
    time.sleep(60)
    said = it.api.said("POST", f"/vms/{ID}/power/start")
    check(said[0] == "ok" and it.there(90) and it.ssh("pgrep -x sleep")[0] == 0, "it goes on where it was, with what was running", said)
    clock = lambda: abs(int(it.ssh("date +%s")[1] or 0) - time.time())
    right = wait(lambda: clock() < 3, 90)
    print(f"    CLOCK after a minute suspended: {'right' if right else f'{clock():.0f} s off'}")


def awake(it):
    """With its memory, which is what a move while it runs takes too."""
    title("a snapshot with its memory, and back")
    api = it.api
    it.ssh("nohup sleep 8888 </dev/null >/dev/null 2>&1 & echo before >/tmp/when")
    said = api.said("POST", f"/vms/{ID}/snapshots", {"name": "awake", "memory": True})
    if not check(said[0] == "ok", "a snapshot is made with its memory", said):
        return
    it.ssh("echo after >/tmp/when; pkill -f 'sleep 8888'")
    said = api.said("POST", f"/vms/{ID}/snapshots/awake/rollback?memory=true")
    check(said[0] == "ok" and it.there(90) and it.ssh("cat /tmp/when; pgrep -f 'sleep 8888' >/dev/null && echo works")[1].split() == ["before", "works"], "it goes on from that moment, with what was running", said, it.ssh("cat /tmp/when"))
    api.do("DELETE", f"/vms/{ID}/snapshots/awake")


def total(it):
    """MiB of memory that its system says that it has."""
    text = it.ssh("awk '/MemTotal/ {print $2 * 1024}' /proc/meminfo 2>/dev/null || sysctl -n hw.physmem64 2>/dev/null | grep . || sysctl -n hw.physmem")[1]
    return int(float(text.split()[-1])) >> 20 if text.split() and re.fullmatch(r"[\d.e+]+", text.split()[-1]) else text


def most(it):
    """How much memory one of 32 bits can use of what it is given."""
    title("how much memory it can use")
    seen = {}
    for given in (2560, 2800, 3072, 4096):
        systems.off(it.api, ID)
        it.api.settings(ID, lambda s: s.update(memory_mib=given))
        it.api.turn(ID, "start")
        seen[given] = total(it) if it.there() else "it does not start"
    print("    MEMORY given and seen, in MiB:", seen, flush=True)
    check(isinstance(seen[2560], int) and seen[2560] > 2300, "it uses all of the most that is recommended for it")
    systems.off(it.api, ID)
    it.api.settings(ID, lambda s: s.update(memory_mib=it.memory))
    it.api.turn(ID, "start")
    it.there()
    if "it does not start" in seen.values():
        starts_alone(it)
        it.api.turn(ID, "start")
        it.there()


def more(it):
    """A processor and memory while it runs. Many of these know neither: then it is said, and it has them from its next start."""
    title("a processor and memory, while it runs")
    count = lambda: it.ssh("nproc 2>/dev/null || sysctl -n hw.ncpu")[1]
    before = count(), total(it)
    for what, change in (("processor", lambda s: s.update(cores=s["cores"] + 1)), ("memory", lambda s: s.update(memory_mib=s["memory_mib"] + 512))):
        _, state, text = it.api.ask(ID, change)
        time.sleep(15)
        print(f"    ONE MORE, {what}: {state} {text}; before {before}, now {(count(), total(it))}; the page says {json.dumps(it.api.vm(ID).get('unsettled'))}", flush=True)
    check(it.ssh("true")[0] == 0, "it goes on")


def snapshot(it):
    title("a snapshot, and back")
    api = it.api
    check(api.said("POST", f"/vms/{ID}/snapshots", {"name": "trial"})[0] == "ok", "a snapshot is made while it runs")
    it.ssh("echo later >/root/later; sync")
    systems.off(api, ID)
    check(api.said("POST", f"/vms/{ID}/snapshots/trial/rollback")[0] == "ok", "it is taken back to it")
    api.turn(ID, "start")
    check(it.there() and it.ssh("test ! -e /root/later")[0] == 0, "it starts, and what was written later is not there")
    api.do("DELETE", f"/vms/{ID}/snapshots/trial")


def backup(it):
    title("a backup, and a machine made from it")
    api, mine = it.api, lambda: [b for b in api.call("GET", "/backups")[1]["items"] if b["vm"] == ID]
    check(api.said("POST", f"/vms/{ID}/backups", {})[0] == "ok" and mine(), "it is backed up while it runs")
    b = max(mine(), key=lambda b: b["created"])
    print("    BACKUP", {k: b.get(k) for k in ("at_rest", "not_at_rest", "size", "stored")})
    systems.off(api, ID)
    had = {v["id"] for v in api.call("GET", "/vms")[1]}
    said = api.said("POST", f"/backups/{b['id']}/restore", {"locations": []})
    new = {v["id"] for v in api.call("GET", "/vms")[1]} - had
    if check(said[0] == "ok" and len(new) == 1, "another machine is made from it", said):
        other = new.pop()
        api.settings(other, lambda s: s.update(networks=[{"mode": "user", "slot": 0, "forwards": [{"host": PORT, "guest": 22}]}]))
        kinds = [api.vm(i)["settings"]["networks"][0].get("model") for i in (ID, other)]
        check(kinds[0] == kinds[1], "its network card is of the same kind", kinds)
        api.turn(other, "start")
        good = it.there()
        Person(api, other, f"{it.work}/screens", it.me.name + "-restored").keep("started")
        check(good, "the new machine starts, and somebody goes in")
        whole(it, "in the machine made from the backup")
        api.said("POST", f"/vms/{other}/power/stop")
        api.do("DELETE", f"/vms/{other}")
    api.turn(ID, "start")
    check(it.there(), "the first one starts again")


def agent(it):
    title("its guest agent")
    state = lambda: (it.api.vm(ID).get("agent") or {}).get("state")
    wait(lambda: state() == "up", 40)
    print("    AGENT by itself:", it.api.vm(ID).get("agent"))
    if state() != "up":
        if not it.s.get("agent"):
            print("    AGENT: none that its own packages have")
            return
        code, text = it.ssh(it.s["agent"], 900)
        print("   ", text[-700:])
        if not check(code == 0, "its packages have it, and it is installed", code):
            return
    check(wait(lambda: state() == "up", 60), "it answers", it.api.vm(ID).get("agent"))


def secure(it):
    title("Secure Boot")
    systems.off(it.api, ID)
    it.api.do("PUT", f"/vms/{ID}/security", {"secure_boot": True, "tpm": False})
    it.api.turn(ID, "start")
    good = it.there()
    it.me.keep("secure")
    on = it.ssh("od -An -t u1 /sys/firmware/efi/efivars/SecureBoot-*")[1].split()
    check(good and on[-1:] == ["1"], "with Secure Boot it starts, and its system says that it is on", on)


def going_off(it):
    """What its journal says of the last time that it went off."""
    print(it.ssh("journalctl -b -1 --no-pager -o short-monotonic | grep -vE 'audit|Deactivated|Stopped|Closed|Removed' | tail -45; journalctl -b -1 --no-pager | grep -iE 'power key|timed out|stop job|killing' | tail")[1][-7000:], flush=True)


def page_off(it):
    title("off, from the page")
    if it.s.get("desktop"):
        # With somebody in it, some desktops ask before.
        threading.Timer(8, lambda: it.me.keep("when it is told")).start()
        late = threading.Timer(40, lambda: (it.me.do("esc"), it.me.keep("what it waits for")))
        late.start()
        began = time.monotonic()
        said = it.api.said("POST", f"/vms/{ID}/power/shutdown")
        # The page waits a minute, which is what the question of some desktops lasts before they go off by themselves.
        good = wait(lambda: it.api.vm(ID)["status"] == "stopped", 60)
        late.cancel()
        if it.s["desktop"].get("asks"):
            # The picture says so: it is a question to whoever is in it, and nobody answers.
            print(f"    WITH SOMEBODY IN IT it asks, and it is {'off' if good else 'on'}: {said}")
        else:
            check(good, f"with somebody in it, it is off {time.monotonic() - began:.0f} s after the page asks", said)
        if not good:
            it.api.said("POST", f"/vms/{ID}/power/stop")
    elif not systems.off(it.api, ID, 240):
        it.me.keep("not off")
    it.api.turn(ID, "start")
    check(it.there(), "and it starts again")
    if it.s.get("offs"):
        going_off(it)


def offs(it):
    """Several times, with somebody in it and without, because it took two minutes once: how often, and what its journal says of it."""
    title("off, once and again")
    times = []
    for turn in range(it.s["offs"]):
        if it.api.vm(ID)["status"] != "running":
            it.api.turn(ID, "start")
        there = it.there()
        time.sleep(40)
        if turn % 2:
            login(it)
        said, began = it.ssh("systemctl list-jobs --no-pager | head -5; loginctl list-sessions --no-legend"), time.monotonic()
        late = threading.Timer(25, lambda: (it.me.do("esc"), it.me.keep(f"after 25 s, turn {turn}")))
        late.start()
        how = it.api.said("POST", f"/vms/{ID}/power/shutdown")
        good = wait(lambda: it.api.vm(ID)["status"] == "stopped", 200)
        late.cancel()
        times.append(round(time.monotonic() - began) if good else None)
        print(f"    TURN {turn}, {'with somebody in it' if turn % 2 else 'with nobody'}: there {there}, {times[-1]} s, {how}, {said}", flush=True)
        if not good:
            it.api.said("POST", f"/vms/{ID}/power/stop")
        if not good or times[-1] > 15:
            it.api.turn(ID, "start")
            it.there()
            going_off(it)
    print("    SECONDS TO GO OFF:", times, flush=True)
    check(None not in times and max(times) < 60, "it goes off each time in less than a minute", times)
    if it.api.vm(ID)["status"] != "running":
        it.api.turn(ID, "start")
        it.there()


def whole(it, when):
    check(it.ssh("cksum /root/kept")[1] == it.sum, "what was written at first is there,", when, it.ssh("cksum /root/kept")[1])


def main(a):
    os.makedirs(f"{a.work}/screens", exist_ok=True)
    systems.WORK, systems.ID = a.work, ID
    api = Node()
    api.login()
    name, bios, model, gib = re.fullmatch(r"(.+?)(-bios)?(?:-(e1000e|e1000|rtl8139|vmxnet3))?(?:-(\d+)g)?", a.name).groups()
    if name not in SYSTEMS:
        raise SystemExit(f"nothing is known of {name}")
    it = It(api, name, a.work, bool(bios), int(gib) * 1024 if gib else a.memory)
    it.model = model
    install(it)
    if it.s["family"] == "dos":
        return
    title("what it has")
    it.sum = it.ssh("dd if=/dev/urandom of=/root/kept bs=65536 count=160 2>/dev/null; sync; cksum /root/kept")[1]
    said = it.ssh(it.family["net"])
    check(said[0] == 0, "it goes out to the network, by name", *(said if said[0] else ()))
    print("    ON:", next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).strip(), flush=True)
    for way, words in (("out of it", "dd if=/dev/zero bs=65536 count=1600 2>/dev/null"), ("into it", "cat >/dev/null")):
        start = time.monotonic()
        with open("/dev/zero", "rb") as zeros:
            r = subprocess.Popen([*it.inside.a, words], stdin=subprocess.PIPE if way == "into it" else subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            for _ in range(1600 if way == "into it" else 0):
                r.stdin.write(zeros.read(65536))
            if r.stdin:
                r.stdin.close()
            r.wait(600)
        print(f"    SPEED {way}, by NAT and SSH, with {it.model or it.advised['card']}: {1600 * 65536 * 8 / 1e6 / (time.monotonic() - start):.0f} Mbit/s", flush=True)
    parts = [*([] if it.bios or not it.s.get("desktop") else [desktop]), page_off, *([offs] if it.bios and it.s.get("offs") else []), agent, disk, suspend, awake, snapshot, backup,
             *([secure] if it.s.get("signed") and not it.bios else []), *([most, more] if it.advised.get("bits") == 32 else [])]
    for part in parts:
        try:
            if api.vm(ID)["status"] != "running":
                api.said("POST", f"/vms/{ID}/power/start")
                it.there()
            part(it)
            whole(it, "after " + part.__name__)
        except (Lost, SystemExit, LookupError, TypeError, ValueError, OSError, subprocess.SubprocessError) as e:
            traceback.print_exc()
            it.me.keep(f"broken {part.__name__}")
            check(False, part.__name__, type(e).__name__, e)
    systems.off(api, ID, 240)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--memory", type=int, help="instead of what the page proposes")
    p.add_argument("name", help=", ".join(SYSTEMS))
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    try:
        main(a)
    except (Lost, SystemExit, LookupError, TypeError, ValueError, OSError, subprocess.SubprocessError) as e:
        traceback.print_exc()
        check(False, type(e).__name__, e)
    if t.failed:
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -40; dmesg | tail -15; df -h / /mnt"))
    print(f"{len(t.failed)} failed", *(" ".join(map(str, f))[:300] for f in t.failed), sep="\n  ")
    sys.exit(bool(t.failed))
