W=${1:-$PWD}/measure; mkdir -p "$W"; cd "$W" || exit 1
free=$(df --output=avail -BG . | tail -1 | tr -dc 0-9); echo "free ${free}G"; [ "$free" -gt 35 ] || { echo "not enough room"; exit 1; }
cat > gone.py <<'P'
import os,sys
for p in sys.argv[1:]:
    f=os.open(p,os.O_RDONLY); os.fsync(f); os.posix_fadvise(f,0,0,os.POSIX_FADV_DONTNEED)
P
t() { local a=$(date +%s.%N); "${@:2}" >/dev/null || echo "FAILED $1"; echo "$1: $(echo "$(date +%s.%N) - $a" | bc 2>/dev/null || python3 -c "import time;print(time.time()-$a)") s"; }
python3 - <<'P'
import os
with open("a.raw","wb") as f:
    for _ in range(640): f.write(os.urandom(1<<24))
    f.flush(); os.fsync(f.fileno())
P
qemu-img convert -f raw -O qcow2 a.raw src.qcow2; python3 gone.py src.qcow2; rm a.raw
for i in 1 2 3; do
rm -f to.qcow2; python3 gone.py src.qcow2
t "round $i copy, source not in memory" sh -c 'qemu-img convert -t writeback -f qcow2 -O qcow2 src.qcow2 to.qcow2 && python3 -c "import os;os.fsync(os.open(\"to.qcow2\",os.O_WRONLY))"'
python3 gone.py to.qcow2
t "round $i compare, target from the drive, source as the copy left it" qemu-img compare -f qcow2 -F qcow2 src.qcow2 to.qcow2
python3 gone.py to.qcow2 src.qcow2
t "round $i compare, both from the drive" qemu-img compare -f qcow2 -F qcow2 src.qcow2 to.qcow2
python3 gone.py to.qcow2
t "round $i only reading the target from the drive" dd if=to.qcow2 of=/dev/null bs=4M status=none
done
free -g | head -2; uptime; cd /; rm -rf $W
