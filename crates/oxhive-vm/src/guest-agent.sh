#!/bin/sh
# From Oxhive: installs the guest agent if the first start could not, and then goes away.
# cloud-init asks for its packages once, and counts it as done even if there was no network.
name=qemu-guest-agent tries=/var/lib/oxhive-guest-agent.tries
say() { echo "$name: $*"; logger -t oxhive-guest-agent -- "$*" 2>/dev/null || true; }
leave() { say "$*"; rm -f "$0" "$tries"; exit 0; }
there() { command -v qemu-ga >/dev/null; }
way() { [ -n "$(ip -4 route show default 2>/dev/null; ip -6 route show default 2>/dev/null)" ]; }

if command -v systemctl >/dev/null; then
  works() { systemctl is-active --quiet $name; }
  begin() { timeout 60 systemctl start $name; }
  unwanted() { case $(systemctl is-enabled $name 2>/dev/null) in masked*) true ;; disabled) [ "$n" -gt 1 ] ;; *) false ;; esac; }
  apart() { systemd-run --quiet --collect --unit oxhive-guest-agent --property RuntimeMaxSec=1800 "$@"; }
else
  works() { rc-service $name status >/dev/null 2>&1; }
  begin() { rc-update add $name default; timeout 60 rc-service $name start; }
  unwanted() { false; }
  apart() { "$@" >/dev/null 2>&1 </dev/null & }
fi

get() {
  if command -v apt-get; then
    export DEBIAN_FRONTEND=noninteractive
    # The system may be updating itself.
    apt() { timeout 900 apt-get -o DPkg::Lock::Timeout=600 "$@"; }
    apt update -q
    # A start that was cut in the middle leaves it half done, and apt refuses to go on.
    [ -z "$(ls /var/lib/dpkg/updates; dpkg --audit)" ] || timeout 300 dpkg --configure -a
    apt install -yq $name
  elif command -v dnf; then timeout 900 dnf install -y $name
  elif command -v yum; then timeout 900 yum install -y $name
  elif command -v zypper; then timeout 900 zypper --non-interactive install $name
  elif command -v apk; then timeout 900 apk add $name
  fi
}

if [ "$1" = install ]; then
  n=1
  get
  there && { works || begin; }
  works && leave "installed, and it answers"
  say "it could not be installed. It is tried again at the next start"
  exit 0
fi

n=$(($(cat $tries 2>/dev/null || echo 0) + 1))
echo $n >$tries
if there && [ -z "$(dpkg --audit $name 2>/dev/null)" ]; then
  unwanted && leave "somebody turned it off, and it stays so"
  works || begin
  works && leave "it answers"
fi
[ $n -lt 10 ] || leave "it does not work after $n starts. It is not tried again"
way || { say "there is no way out of this machine, so it cannot be installed. It is tried again at the next start"; exit 0; }
# Apart: the end of the start does not wait for it.
apart "$0" install || say "it could not be left installing"
exit 0
