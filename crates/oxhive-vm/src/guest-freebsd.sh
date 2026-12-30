#!/bin/sh
# Written by Oxhive for FreeBSD, which runs it once, at the end of its first start. In other systems nobody runs it, and it does nothing.
[ "$(uname)" = FreeBSD ] || exit 0
pkg install -y sudo
echo 'USER ALL=(ALL) NOPASSWD:ALL' >/usr/local/etc/sudoers.d/oxhive
chmod 440 /usr/local/etc/sudoers.d/oxhive
sysrc qemu_guest_agent_enable=YES
sysrc kld_list+=virtio_console
kldload -n virtio_console
service qemu-guest-agent start
