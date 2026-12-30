# What against.py needs, so that it can work without a network.
FROM debian:13
RUN dpkg --add-architecture arm64 && apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends \
    qemu-system-x86 qemu-system-arm qemu-utils seabios ipxe-qemu python3 gcc libc6-dev gcc-aarch64-linux-gnu libc6-dev-arm64-cross iproute2 cpio xz-utils kmod >/dev/null
RUN for a in amd64 arm64; do mkdir -p /kernels/$a && cd /kernels/$a && \
    n=$(apt-cache depends linux-image-cloud-$a:$a | sed -n 's/^ *Depends: \(linux-image-[^: ]*\).*/\1/p' | head -1) && apt-get -qq download "$n:$a"; done; ls -l /kernels/*
