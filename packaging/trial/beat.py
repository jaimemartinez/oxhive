#!/usr/bin/python3
"""Runs inside the machine that moves: sends a packet every 5 ms to HOST PORT, and says in it how its TPM is.

    beat.py HOST PORT [busy]

A packet has the start of the machine, its own number, the last number that is safe on the disk and the TPM (`-` if there is none).
`busy` also changes 50 MiB of memory per second and writes files all the time.
"""
import mmap, os, socket, struct, sys, threading, time

TPM = "/dev/tpmrm0"
to = (sys.argv[1], int(sys.argv[2]))
boot = open("/proc/sys/kernel/random/boot_id").read().strip()[:8]
tpm = "-"
NOTE = "/var/lib/beat"
kept = int(open(NOTE).read()) if os.path.exists(NOTE) else 0


def ask(f, cmd):
    os.write(f, bytes.fromhex(cmd))
    r = os.read(f, 4096)
    code = struct.unpack(">I", r[6:10])[0]
    if code:
        raise OSError(f"the TPM answers {code:#x}")
    return r[10:]


def keys():
    """PCR 16 is changed once and has to stay so; the count of starts has to go up by one with each start."""
    global tpm
    if not os.path.exists(TPM):
        return
    f = os.open(TPM, os.O_RDWR)
    ask(f, "800200000041" "00000182" "00000010" "00000009" "40000009" "0000" "00" "0000" "00000001" "000b" + "5a" * 32)
    first = None
    while True:
        try:
            pcr = ask(f, "80010000001400" "00017e" "00000001" "000b" "03" "000001")[-32:].hex()[:8]
            first = first or pcr
            tpm = f"{pcr}:{struct.unpack('>I', ask(f, '80010000000a00000181')[16:20])[0]}:{'same' if pcr == first else 'CHANGED'}"
        except OSError as e:
            tpm = f"ERROR:{e}".replace(" ", "_")
        time.sleep(0.05)


def keep():
    """Only said once it is on the disk: after a power cut there has to be that number at least."""
    global kept
    folder = os.open(os.path.dirname(NOTE), os.O_RDONLY)
    while True:
        with open(NOTE + ".new", "w") as f:
            f.write(str(kept + 1))
            f.flush()
            os.fsync(f.fileno())
        os.rename(NOTE + ".new", NOTE)
        os.fsync(folder)
        kept += 1
        time.sleep(0.05)


def busy():
    size, step = 256 << 20, 1 << 20
    m, at = mmap.mmap(-1, size), 0
    while True:
        m[at:at + step] = os.urandom(4096) * (step // 4096)
        at = (at + step) % size
        time.sleep(0.02)


def files():
    n = 0
    while True:
        with open(f"/var/tmp/busy{n % 8}", "wb") as f:
            f.write(os.urandom(1 << 20))
            f.flush()
            os.fsync(f.fileno())
        n += 1


for work in (keys, keep, *((busy, files) if "busy" in sys.argv else ())):
    threading.Thread(target=work, daemon=True).start()
s, n = socket.socket(socket.AF_INET, socket.SOCK_DGRAM), 0
while True:
    n += 1
    try:
        s.sendto(f"{boot} {n} {kept} {tpm}".encode(), to)
    except OSError:
        pass
    time.sleep(0.005)
