#!/bin/sh
# A node with Debian 13, for the trials on a computer of GitHub, which has another system: a container with systemd, the devices of the
# computer and the packages of Debian. Its kernel is still that of the computer. Only for a computer that is thrown away.
#
#   packaging/trial/debian13.sh start [PACKAGE...]   makes it, with the package of Oxhive that is in deb/, and with our QEMU
#                                                    if qemu/ has what packaging/qemu/server/build.sh leaves
#   packaging/trial/debian13.sh run COMMAND...       in it, in this folder
set -eu
what=$1
shift
case $what in
start)
    # The image forbids that a package starts its services. An installed Debian does not have that.
    printf '%s\n' 'FROM debian:13' 'ENV DEBIAN_FRONTEND=noninteractive' \
        'RUN apt-get update -q && apt-get install -qy --no-install-recommends systemd systemd-sysv systemd-resolved dbus udev kmod iproute2 procps ca-certificates curl openssh-client python3 && rm -f /usr/sbin/policy-rc.d && systemctl mask getty@tty1.service' \
        'STOPSIGNAL SIGRTMIN+3' 'CMD ["/sbin/init"]' | sudo docker build -q -t debian13-node -
    sudo mkdir -p /var/tmp/oxhive-data
    # Its machines are on the drive of the computer, and not on the layers of the container.
    sudo docker run -d --name node --privileged --cgroupns private --tmpfs /run --tmpfs /run/lock -v /var/tmp:/var/tmp -v /var/tmp/oxhive-data:/var/lib/oxhive \
        -v /lib/modules:/lib/modules:ro -v /opt/hostedtoolcache:/opt/hostedtoolcache:ro -v "$PWD:$PWD" -w "$PWD" debian13-node >/dev/null
    for _ in $(seq 60); do
        case $(sudo docker exec node systemctl is-system-running 2>/dev/null || true) in running | degraded) break ;; esac
        sleep 1
    done
    # Nobody makes there the devices that the kernel adds later.
    sudo docker exec node sh -c 'for i in $(seq 0 31); do [ -e /dev/loop$i ] || mknod /dev/loop$i b 7 $i; done'
    sudo docker exec node sh -c 'apt-get update -q; apt-get install -qy --no-install-recommends "$@" ./deb/*.deb' sh "$@"
    if [ -d qemu ]; then sudo docker exec node sh -c 'cd qemu && sha256sum --check --quiet SHA256SUMS && apt-get install -qy --no-install-recommends ./*.deb && systemctl restart oxhive'; fi
    sudo docker exec node sh -c '. /etc/os-release; echo "$PRETTY_NAME, Linux $(uname -r)"; qemu-system-x86_64 --version | head -1; dpkg -l ovmf seabios | tail -2; systemctl --failed --no-legend; ls -l /dev/kvm; df -h /var/lib/oxhive
        for _ in $(seq 60); do systemctl is-active -q oxhive && exit; sleep 1; done; systemctl status --no-pager oxhive; journalctl --no-pager -n 80; exit 1'
    ;;
run) exec sudo --preserve-env=GITHUB_ACTIONS,GH_TOKEN docker exec -e "PATH=$PATH:/usr/sbin:/sbin" -e PYTHONUNBUFFERED=1 -e GITHUB_ACTIONS -e GH_TOKEN node "$@" ;;
*) exit 2 ;;
esac
