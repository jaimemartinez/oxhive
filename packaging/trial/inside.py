"""Machines of the trials with separate servers: a cloud image with a program of ours that starts by itself, imported in a
server, and orders inside of it."""
import base64, os, time

from installed import check, wait
from servers import patience

UNIT = """[Unit]
Description=Of the trial
After=local-fs.target
[Service]
ExecStart=/usr/bin/python3 -u /usr/local/sbin/of-trial
Restart=on-failure
RestartSec=3
[Install]
WantedBy=multi-user.target
"""

# It does what it is told at a port that is only published on the server where the machine is. The file /root/at-start
# is done first, at each start.
OBEYS = r"""#!/usr/bin/python3
import http.server, os, subprocess, time
# Nobody told the image which cards it has. The one for the orders is the one where QEMU answers.
sh = lambda *a: subprocess.run(a, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
def way_in():
    for c in sorted(os.listdir("/sys/class/net")):
        if c != "lo":
            sh("ip", "link", "set", c, "up")
            sh("ip", "addr", "add", "10.0.2.15/24", "dev", c)
            if sh("ping", "-c", "1", "-W", "2", "-I", c, "10.0.2.2"):
                return True
            sh("ip", "addr", "del", "10.0.2.15/24", "dev", c)
while not way_in():
    time.sleep(1)
if os.path.exists("/root/at-start"):
    subprocess.Popen(["bash", "/root/at-start"])
class Obeys(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        order = self.rfile.read(int(self.headers["content-length"])).decode()
        r = subprocess.run(["timeout", "120", "bash", "-c", order], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.send_response(200)
        self.send_header("x-code", str(r.returncode))
        self.send_header("content-length", str(len(r.stdout)))
        self.end_headers()
        self.wfile.write(r.stdout)
    def log_message(self, *_):
        pass
http.server.ThreadingHTTPServer(("", 99), Obeys).serve_forever()
"""


# What answers in each machine. Port 53 of UDP is taken by the names of Ubuntu.
SERVES = r"""for p in 5432 5433 5434; do python3 -c "
import socketserver, sys, time
class H(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.sendall(b'hello\n')
        try:
            while d := self.request.recv(4096): self.request.sendall(d)
        except OSError: pass
socketserver.ThreadingTCPServer.allow_reuse_address = True
socketserver.ThreadingTCPServer(('', $p), H).serve_forever()" & done
python3 -c "
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(('', 5430))
while True: d, a = s.recvfrom(4096); s.sendto(d, a)" &
"""
# Whether there is an answer: `yes`, or why not.
CALL = r"""python3 -c "
import socket, sys
kind, ip, port = '{0}', '{1}', {2}
try:
    if kind == 'udp':
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.settimeout(3); s.sendto(b'x', (ip, port)); s.recv(9)
    else:
        s = socket.create_connection((ip, port), 3); s.settimeout(3); assert s.recv(9)
    print('yes')
except Exception as e: print('no', type(e).__name__)" """


CONSOLE = r"""import base64, os, re, socket, struct, sys
s = socket.create_connection(("127.0.0.1", 8080), 5)
s.sendall((f"GET /api/vms/{sys.argv[1]}/serial HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nOrigin: http://127.0.0.1:8080\r\nCookie: {sys.argv[2]}\r\n"
    f"Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\n\r\n").encode())
got = b""
try:
    while d := s.recv(65536): got += d
except OSError: pass
head, _, got = got.partition(b"\r\n\r\n")
text = b""
while len(got) >= 2:
    n, at = got[1] & 127, 2
    if n == 126: n, at = struct.unpack(">H", got[2:4])[0], 4
    elif n == 127: n, at = struct.unpack(">Q", got[2:10])[0], 10
    text += got[at:at + n]; got = got[at + n:]
print(head.split(b"\r\n")[0].decode(), re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]|[^\x20-\x7e\n]", "", text.decode(errors="replace")), sep="\n")
"""


def task(a, method, path, body=None, limit=300):
    """What it says when it goes wrong, or nothing."""
    s, v = a.api(method, path, body)
    if s == 202:
        def ended():
            x = a.api("GET", f"/tasks/{v['task']}")[1]
            return x if isinstance(x, dict) and x.get("state") in ("ok", "error") else None
        v = wait(ended, limit)
        return None if v and v["state"] == "ok" else str(v)
    return None if s < 300 else f"{s} {v}"


def must(e):
    if e:
        raise SystemExit(e)


def write(a, path, text, mode=644):
    a.sh(f"echo {base64.b64encode(text.encode()).decode()} | base64 -d >{path} && chmod {mode} {path}")


def image(a, cloud, program, work, more=""):
    """The image with the program, made in the server itself and kept there for `bring`. `more` is done with its files in the folder `m`."""
    os.makedirs(work, exist_ok=True)
    for name, v in (("of-trial", program), ("of-trial.service", UNIT)):
        with open(f"{work}/{name}", "w") as f:
            f.write(v)
        a.put(f"{work}/{name}", f"/root/{name}")
    a.put(cloud, "/root/cloud.img")
    code, text = a.run("""set -e; cd /root; mkdir -p m; qemu-img convert -O raw cloud.img cloud.raw; rm cloud.img
l=$(losetup -fP --show cloud.raw); udevadm settle; mount ${l}p1 m
install -m 755 of-trial m/usr/local/sbin/of-trial; install -m 644 of-trial.service m/etc/systemd/system/of-trial.service
ln -s /etc/systemd/system/of-trial.service m/etc/systemd/system/multi-user.target.wants/of-trial.service
# There is nobody to configure it, and what looks for them takes minutes in a machine inside of a machine.
touch m/etc/cloud/cloud-init.disabled; for u in snapd.service snapd.socket snapd.seeded.service; do ln -sf /dev/null m/etc/systemd/system/$u; done
# The partitions of /boot are of no use once it runs, and one that takes more than 90 s to appear leaves it in the emergency shell.
sed -i -E '/^[^#]\\S*\\s+\\/boot/d' m/etc/fstab; grep /boot m/etc/fstab && exit 1 || :
""" + more + """
umount m; losetup -d $l; qemu-img convert -O qcow2 cloud.raw ready.qcow2; rm cloud.raw""", limit=900)
    if code:
        raise SystemExit(f"the image is not ready: {text[-2000:]}")


def bring(a, id, name, memory=512, file="ready.qcow2", **more):
    """Makes a machine from a file of /root. An import deletes the file that was uploaded, as the page says, so each one gets its own."""
    code, text = a.run(f"install -o oxhive -g oxhive -m 600 /root/{file} /var/lib/oxhive/import/{file}", limit=300)
    must(code != 0 and f"the image is not there to import: {text}")
    must(task(a, "POST", f"/imports/{file}", {"id": id, "name": name, "cores": 1, "memory_mib": memory, "bus": "virtio", **more}, 900))


def machine(a, id, name, networks, memory=512, **more):
    bring(a, id, name, memory)
    s = a.api("GET", f"/vms/{id}")[1]["settings"]
    s.update(networks=networks, autostart={}, **more)
    must(task(a, "PUT", f"/vms/{id}", s))


class Inside:
    """A machine with the image that obeys. Its first card is a way in for the orders and nothing else."""

    def __init__(self, a, id, name, network, more=()):
        self.a, self.id, self.name = a, id, name
        machine(a, id, name, [{"mode": "user", "forwards": [{"host": 20000 + id, "guest": 99}]}, {"mode": "named", "network": network}, *more])

    def start(self):
        must(task(self.a, "POST", f"/vms/{self.id}/power/start"))

    def run(self, order, limit=60):
        write(self.a, f"/root/order-{self.id}", order)
        code, text = self.a.run(f"curl -sS -m {limit} -D /root/head-{self.id} --data-binary @/root/order-{self.id} http://127.0.0.1:{20000 + self.id}/ && grep -qi '^x-code: 0' /root/head-{self.id}", limit=limit + 10)
        return code, text

    def says(self):
        """What it wrote in its text console, which Oxhive keeps from the start: first what went wrong, and then the end."""
        self.a.api("GET", "/vms")
        write(self.a, "/root/console.py", CONSOLE)
        return self.a.run(f"python3 /root/console.py {self.id} '{self.a.cookie}' >/root/console.txt; grep -nE '\\[ *(TIME|DEPEND|FAILED)|Timed out|Dependency' /root/console.txt | head -n 40; echo ---; tail -n 60 /root/console.txt")[1]

    def ready(self, seconds=1200):
        return wait(lambda: self.run("true", 5)[0] == 0, patience(seconds))

    def serve(self):
        """Its address in the network, and what answers there, now and at each start."""
        port = next(p for p in self.a.api("GET", "/networks")[1]["data"]["ports"] if p["vm"] == f"vm-{self.id}")
        self.mac, self.ip = port["mac"], port["ips"][0]
        setup = f"""c=$(basename $(dirname $(grep -il {self.mac} /sys/class/net/*/address)))
ip addr flush dev $c; ip addr add {self.ip}/24 dev $c; ip link set $c up
""" + SERVES
        self.run(f"cat >/root/at-start <<'END'\n{setup}\nEND\nsetsid bash /root/at-start >/dev/null 2>&1 &")
        # In a computer where each one takes minutes to start, this is not of seconds either.
        has = wait(lambda: self.ip in self.run("ip -br addr")[1], patience(60))
        check(has, self.name, self.run("ip -br addr")[1].replace("\n", " "))
        listens = lambda: {l.split()[4].rsplit(":", 1)[1] for l in self.run("ss -Hlntu")[1].splitlines() if len(l.split()) > 4}
        check(wait(lambda: {"5430", "5432", "5433", "5434"} <= listens(), patience(60)), self.name, "answers at its ports")

    def call(self, to, kind, port):
        return self.run(CALL.format(kind, to.ip, port))[1].strip().startswith("yes")


def begin(machines):
    # One after another: inside of a virtual server each one takes a whole processor for minutes.
    for m in machines:
        since = time.time()
        m.start()
        if not check(m.ready(), m.name, f"has started, in {time.time() - since:.0f} s"):
            print(m.a.run("tail -n 40 /var/lib/oxhive/logs/vm.log; ls -l /dev/kvm; uptime")[1])
            print(m.says())
            raise SystemExit("it cannot go on")
    for m in machines:
        m.serve()
