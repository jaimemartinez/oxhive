#!/usr/bin/env python3
"""What the network inside of the program answers to a guest, frame by frame. The guest is this file: no machine starts.

    packaging/engine/nat.py OUT PROGRAM [PROGRAM...]      each one writes OUT/N.json, and with two what is not the same is said

It changes /etc/resolv.conf and listens at the port 53 of 127.0.0.1, so it goes in a container. PROGRAM is a qemu-system-*, or ours that does the same with the same arguments."""
import json, os, re, select, socket, struct, subprocess, sys, tempfile, threading, time

ME, ALL = bytes.fromhex("525400123456"), b"\xff" * 6
GUEST, HOST, DNS = "10.0.2.15", "10.0.2.2", "10.0.2.3"
ip4, ip6 = socket.inet_aton, lambda a: socket.inet_pton(socket.AF_INET6, a)


def total(data):
    if len(data) & 1:
        data += b"\0"
    n = sum(struct.unpack(f">{len(data) // 2}H", data))
    while n >> 16:
        n = (n & 0xFFFF) + (n >> 16)
    return ~n & 0xFFFF


def eth(kind, rest, to=ALL):
    return to + ME + struct.pack(">H", kind) + rest


def v4(proto, rest, to, by=GUEST, ttl=64, ident=7, frag=0, options=b"", mac=None):
    head = lambda s: struct.pack(">BBHHHBBH4s4s", 0x45 + len(options) // 4, 0, 20 + len(options) + len(rest), ident, frag, ttl, proto, s, ip4(by), ip4(to)) + options
    return eth(0x800, head(total(head(0))) + rest, mac or b"\x52\x55" + ip4(to))


def v6(proto, rest, to, by="fec0::5054:ff:fe12:3456", hops=255, mac=None):
    return eth(0x86DD, struct.pack(">IHBB", 6 << 28, len(rest), proto, hops) + ip6(by) + ip6(to) + rest, mac or b"\x52\x56\0\0\0\2")


def summed(proto, rest, to, by, at):
    pack = ip4 if "." in to else ip6
    s = total(pack(by) + pack(to) + struct.pack(">II", len(rest), proto) + rest)
    return rest[:at] + struct.pack(">H", s or 0xFFFF) + rest[at + 2:]


def udp(data, to, port, by=GUEST, own=1000, **more):
    rest = summed(17, struct.pack(">HHHH", own, port, 8 + len(data), 0) + data, to, by, 6)
    return (v4 if "." in to else v6)(17, rest, to, by, **more)


def tcp(flags, seq, ack, to, port, data=b"", by=GUEST, own=2000, window=0xFFFF, options=b"", **more):
    rest = summed(6, struct.pack(">HHIIBBHHH", own, port, seq & 0xFFFFFFFF, ack & 0xFFFFFFFF, (5 + len(options) // 4) << 4, flags, window, 0, 0) + options + data, to, by, 16)
    return (v4 if "." in to else v6)(6, rest, to, by, **more)


def icmp6(kind, code, rest, to, by="fec0::5054:ff:fe12:3456", **more):
    return v6(58, summed(58, bytes([kind, code, 0, 0]) + rest, to, by, 2), to, by, **more)


def shown(f):
    """A frame in words, with nothing left out."""
    out = {"to": f[:6].hex(), "by": f[6:12].hex(), "kind": f[12:14].hex()}
    p = f[14:]
    if out["kind"] == "0806":
        return {**out, "arp": p[:28].hex(), "len": len(f)}
    if out["kind"] == "0800" and len(p) >= 20:
        n, size = (p[0] & 15) * 4, struct.unpack(">H", p[2:4])[0]
        out |= {"ip": f"{socket.inet_ntoa(p[12:16])}>{socket.inet_ntoa(p[16:20])}", "tos": p[1], "frag": p[6:8].hex(), "ttl": p[8], "good": total(p[:n]) == 0, "options": p[20:n].hex(), "len": len(f)}
        proto, body, pseudo = p[9], p[n:size], p[12:20]
        if int(out["frag"], 16) & 0x3FFF:
            return {**out, "proto": proto, "piece": body.hex()}
    elif out["kind"] == "86dd" and len(p) >= 40:
        size = struct.unpack(">H", p[4:6])[0]
        out |= {"ip": f"{socket.inet_ntop(socket.AF_INET6, p[8:24])}>{socket.inet_ntop(socket.AF_INET6, p[24:40])}", "first": p[:4].hex(), "ttl": p[7], "len": len(f)}
        proto, body, pseudo = p[6], p[40:40 + size], p[8:40]
    else:
        return {**out, "rest": p.hex()}
    ok = total(pseudo + struct.pack(">II", len(body), proto) + body) == 0
    if proto == 17:
        a, b, n, s = struct.unpack(">HHHH", body[:8])
        return {**out, "udp": f"{a}>{b}", "size": n, "sum": "none" if not s else ok, "data": body[8:].hex()}
    if proto == 6:
        a, b, seq, ack, off, flags, window, _, urgent = struct.unpack(">HHIIBBHHH", body[:20])
        n = (off >> 4) * 4
        names = "".join(c for i, c in enumerate("FSRPAUEC") if flags >> i & 1)
        return {**out, "tcp": f"{a}>{b}", "flags": names, "seq": seq, "ack": ack, "window": window, "urgent": urgent, "tcpoptions": body[20:n].hex(), "sum": ok, "data": body[n:].hex()}
    if proto == 1:
        return {**out, "icmp": body.hex(), "sum": total(body) == 0}
    return {**out, "proto": proto, "body": body.hex(), "sum": ok}


class Net:
    def __init__(self, program, user="", more=(), wait=0.0):
        self.at = tempfile.TemporaryDirectory()
        d = self.at.name
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8 << 20)
        self.s.bind(f"{d}/me")
        args = [program, "-machine", "none", "-nodefaults", "-display", "none", "-qmp", "stdio", "-netdev", "user,id=u" + (user and "," + user), "-netdev", "hubport,id=a,hubid=0,netdev=u",
                "-netdev", f"dgram,id=d,local.type=unix,local.path={d}/it,remote.type=unix,remote.path={d}/me", "-netdev", "hubport,id=b,hubid=0,netdev=d", *more]
        self.log = open(f"{d}/log", "w+")
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, text=True)
        self.ok = bool(self.p.stdout.readline())
        if self.ok:
            self.qmp("qmp_capabilities")
            self.s.connect(f"{d}/it")

    def qmp(self, order, **with_):
        self.p.stdin.write(json.dumps({"execute": order, "arguments": with_}) + "\n")
        self.p.stdin.flush()
        while "event" in (a := json.loads(self.p.stdout.readline())):
            pass
        return a.get("return", a.get("error"))

    def hmp(self, line):
        return self.qmp("human-monitor-command", **{"command-line": line})

    def one(self, limit=2.0):
        return self.s.recv(1 << 17) if select.select([self.s], [], [], limit)[0] else None

    def ask(self, *frames, wait=0.25, most=60):
        """Sends them, and what comes until nothing comes in that time."""
        for f in frames:
            self.s.send(f)
        out = []
        while len(out) < most and (f := self.one(wait)) is not None:
            out.append(shown(f))
        return out

    def said(self):
        self.log.flush()
        with open(self.log.name) as f:
            return [re.sub(r"^\S+: ", "", l.strip().replace(self.at.name, "DIR")) for l in f if l.strip()]

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.p.kill()
        self.p.wait()
        self.log.close()
        self.s.close()
        self.at.cleanup()


# DHCP and BOOTP.
def bootp(kind=None, options=b"", mac=ME, magic=True, ident=0x11223344, flags=0, mine="0.0.0.0", by="0.0.0.0", to="255.255.255.255", op=1):
    b = struct.pack(">BBBBIHH4s4s4s4s", op, 1, 6, 0, ident, 0, flags, ip4(mine), bytes(4), bytes(4), bytes(4)) + mac.ljust(16, b"\0") + bytes(192)
    b += b"\x63\x82\x53\x63" if magic else b""
    if magic:
        b += (bytes([53, 1, kind]) if kind else b"") + options + b"\xff"
    return udp(b.ljust(300, b"\0"), to, 67, by, 68, mac=ALL)


def dhcp_cases(n):
    a = lambda i: bytes.fromhex("5254001234") + bytes([i])
    wants = bytes([55, 8, 1, 3, 6, 12, 15, 66, 67, 119])
    want = lambda ip: bytes([50, 4]) + ip4(ip)
    yield "discover", n.ask(bootp(1))
    yield "discover with a list", n.ask(bootp(1, wants))
    yield "discover again, asking for an address", n.ask(bootp(1, want("10.0.2.20")))
    yield "request", n.ask(bootp(3, want(GUEST)))
    yield "request with a server", n.ask(bootp(3, want(GUEST) + bytes([54, 4]) + ip4(HOST)))
    yield "request of another server", n.ask(bootp(3, want(GUEST) + bytes([54, 4]) + ip4("10.0.2.9")))
    yield "request by its address", n.ask(bootp(3, mine=GUEST, by=GUEST, to=HOST))
    yield "another mac", n.ask(bootp(1, mac=a(1)))
    yield "another mac asks for one that is taken", n.ask(bootp(3, want(GUEST), mac=a(2)))
    yield "another mac asks for one that is free", n.ask(bootp(3, want("10.0.2.22"), mac=a(3)))
    yield "one of another net", n.ask(bootp(3, want("198.51.100.5"), mac=a(4)))
    yield "one beyond", n.ask(bootp(3, want("10.0.2.100"), mac=a(5)))
    for kind in (0, 2, 4, 5, 6, 7, 8, 9):
        yield f"kind {kind}", n.ask(bootp(kind, mine=GUEST, by=GUEST))
    yield "after the release", n.ask(bootp(1, mac=a(6)))
    yield "bootp", n.ask(bootp(magic=False, mac=a(7)))
    yield "bootp with the magic", n.ask(bootp(mac=a(8)))
    yield "with the flag of broadcast", n.ask(bootp(1, flags=0x8000))
    yield "an answer", n.ask(bootp(1, op=2))
    yield "to the host", n.ask(bootp(1, to=HOST))
    yield "to the names", n.ask(bootp(1, to=DNS))
    yield "to another", n.ask(bootp(1, to="10.0.2.77"))
    yield "short", n.ask(udp(b"\1\1\6\0", "255.255.255.255", 67, "0.0.0.0", 68, mac=ALL))
    yield "an option that goes beyond", n.ask(bootp(1, bytes([12, 255, 65])))
    yield "many", [n.ask(bootp(1, mac=bytes.fromhex("52540013") + bytes([0, i])), wait=0.1) for i in range(20)]


def arp(what, by=GUEST, op=1, to=ALL, mac=ME):
    return eth(0x806, struct.pack(">HHBBH6s4s6s4s", 1, 0x800, 6, 4, op, mac, ip4(by), bytes(6), ip4(what)), to)


def arp_cases(n):
    for a in (HOST, DNS, "10.0.2.4", GUEST, "10.0.2.99", "10.0.2.0", "10.0.2.255", "8.8.8.8", "0.0.0.0"):
        yield a, n.ask(arp(a))
    yield "of nobody", n.ask(arp(HOST, by="0.0.0.0"))
    yield "of another net", n.ask(arp(HOST, by="1.2.3.4"))
    yield "an answer", n.ask(arp(HOST, op=2))
    yield "short", n.ask(arp(HOST)[:30])


def ping(to, data=b"abcdefgh", **more):
    b = struct.pack(">BBHHH", 8, 0, 0, 5, 1) + data
    return v4(1, b[:2] + struct.pack(">H", total(b)) + b[4:], to, **more)


def ip_cases(n):
    n.ask(arp(HOST))
    for a in (HOST, DNS, "10.0.2.4", "10.0.2.255", "255.255.255.255", "127.0.0.1", "224.0.0.1", "0.0.0.0"):
        yield f"ping {a}", n.ask(ping(a), wait=0.5)
    yield "ping of nothing", n.ask(ping(HOST, b""))
    yield "ping with a bad sum", n.ask(ping(HOST)[:-1] + b"x")
    yield "ping of another", n.ask(ping(HOST, by="10.0.2.44"))
    yield "ping of another net", n.ask(ping(HOST, by="1.2.3.4"))
    yield "ping with options", n.ask(ping(HOST, options=b"\1\1\1\1"))
    for ttl in (0, 1, 2):
        yield f"ttl {ttl}", n.ask(ping(HOST, ttl=ttl)) + n.ask(udp(b"x", HOST, 7777, ttl=ttl))
    yield "big ping", n.ask(ping(HOST, bytes(range(256)) * 5 + bytes(100)))
    whole = ping(HOST, bytes(2000))[34:]
    yield "ping in pieces", n.ask(v4(1, whole[:1480], HOST, frag=0x2000), v4(1, whole[1480:], HOST, frag=185))
    yield "in pieces, the last first", n.ask(v4(1, whole[1480:], HOST, frag=185, ident=8), v4(1, whole[:1480], HOST, frag=0x2000, ident=8))
    yield "in pieces, one on another", n.ask(v4(1, whole[:1480], HOST, frag=0x2000, ident=9), v4(1, whole[1400:], HOST, frag=175, ident=9))
    yield "a piece without the rest", n.ask(v4(1, whole[:1480], HOST, frag=0x2000, ident=10))
    yield "without pieces allowed", n.ask(ping(HOST, frag=0x4000))
    good = bytearray(ping(HOST))
    for name, at, value in (("version", 14, 0x55), ("short head", 14, 0x44), ("long head", 14, 0x4F), ("long", 17, 200), ("short", 17, 24), ("less than its head", 17, 10), ("sum", 24, good[24] ^ 1)):
        bad = bytearray(good)
        bad[at] = value
        if at != 24:
            bad[24:26] = b"\0\0"
            bad[24:26] = struct.pack(">H", total(bytes(bad[14:14 + (bad[14] & 15) * 4])))
        yield f"bad {name}", n.ask(bytes(bad))
    yield "with more after it", n.ask(ping(HOST) + b"zzzz")
    yield "another protocol", n.ask(v4(47, b"abcdefgh", HOST))
    yield "a time request", n.ask(v4(1, struct.pack(">BBHHH", 13, 0, total(struct.pack(">BBHHH", 13, 0, 0, 5, 1) + bytes(12)), 5, 1) + bytes(12), HOST))
    yield "another kind of frame", n.ask(eth(0x1234, b"abcdefgh"))


class Server:
    """What is outside: it says back what comes, over TCP and UDP, at a port of 127.0.0.1 and ::1."""

    def __init__(self, port, say=lambda d: b"<" + d + b">", host="127.0.0.1"):
        family = socket.AF_INET6 if ":" in host else socket.AF_INET
        self.t, self.u, self.seen = socket.socket(family), socket.socket(family, socket.SOCK_DGRAM), []
        for s in (self.t, self.u):
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            s.bind((host, port))
        self.t.listen(8)
        self.port, self.say = self.t.getsockname()[1], say
        threading.Thread(target=self.datagrams, daemon=True).start()

    def datagrams(self):
        while True:
            try:
                data, who = self.u.recvfrom(1 << 16)
                self.seen.append(data)
                if (back := self.say(data)) is not None:
                    self.u.sendto(back, who)
            except OSError:
                return

    def take(self, limit=2.0):
        self.t.settimeout(limit)
        try:
            c = self.t.accept()[0]
            c.settimeout(limit)
            return c
        except OSError:
            return None


def udp_cases(n):
    out = Server(0)
    n.ask(arp(HOST))
    yield "one", n.ask(udp(b"hello", HOST, out.port))
    yield "again", n.ask(udp(b"hello", HOST, out.port))
    yield "to 127.0.0.1", n.ask(udp(b"hello", "127.0.0.1", out.port))
    yield "by its name", n.ask(udp(b"hello", DNS, out.port))
    yield "to everybody", n.ask(udp(b"hello", "10.0.2.255", out.port, mac=ALL)) + n.ask(udp(b"hello", "255.255.255.255", out.port, mac=ALL))
    yield "of nothing", n.ask(udp(b"", HOST, out.port))
    yield "without a sum", n.ask(v4(17, struct.pack(">HHHH", 1000, out.port, 13, 0) + b"hello", HOST))
    yield "with a bad sum", n.ask(v4(17, struct.pack(">HHHH", 1000, out.port, 13, 5) + b"hello", HOST))
    yield "longer than it is", n.ask(v4(17, struct.pack(">HHHH", 1000, out.port, 99, 0) + b"hello", HOST))
    yield "shorter than it is", n.ask(v4(17, struct.pack(">HHHH", 1000, out.port, 10, 0) + b"hello", HOST))
    yield "less than a head", n.ask(v4(17, struct.pack(">HHHH", 1000, out.port, 3, 0) + b"hello", HOST))
    out.say = lambda d: b"y" * 4000
    yield "a big answer", n.ask(udp(b"hello", HOST, out.port))
    yield "nobody there", n.ask(udp(b"hello", HOST, 9, own=1001), wait=0.5)
    out.say = lambda d: b"[" + d + b"]"
    yield "a name", n.ask(udp(b"who is it", DNS, 53, own=1002), wait=0.5)


def options(b):
    return b + bytes(-len(b) % 4)


SIZE = b"\2\4\5\xb4"


def tcp_cases(n, to=HOST, by=GUEST, host="127.0.0.1"):
    out = Server(0, host=host)
    port = out.port
    if "." in to:
        n.ask(arp(HOST))
    T = lambda flags, seq, ack, data=b"", **m: tcp(flags, seq, ack, to, m.pop("port", port), data, by, **m)

    def begin(own, options=SIZE, window=0xFFFF):
        a = n.ask(T(2, 1000, 0, own=own, options=options, window=window), wait=0.5)
        c = out.take()
        if not a or c is None:
            return a, None, 0
        return a, c, a[0]["seq"] + 1

    first, c, s = begin(2000)
    yield "calls", first
    yield "it is there", n.ask(T(16, 1001, s))
    yield "says", n.ask(T(24, 1001, s, b"hello")) + [c.recv(100).decode()]
    yield "says it again", n.ask(T(24, 1001, s, b"hello"))
    yield "says part again", n.ask(T(24, 1003, s, b"lloMORE")) + [c.recv(100).decode()]
    yield "a hole", n.ask(T(24, 1015, s, b"zzzz"))
    yield "the hole is closed", n.ask(T(24, 1010, s, b"yyyyy")) + [c.recv(100).decode()]
    yield "far beyond", n.ask(T(24, 1019 + 500000, s, b"zzzz"))
    yield "urgent", n.ask(T(16 | 32, 1019, s, b"!"))
    c.send(b"answer")
    yield "hears", n.ask()
    yield "says that it heard", n.ask(T(16, 1020, s + 6))
    c.send(b"x" * 5000)
    yield "hears much", n.ask()
    yield "heard a part", n.ask(T(16, 1020, s + 6 + 1460))
    yield "heard all", n.ask(T(16, 1020, s + 6 + 5000))
    s += 5006
    yield "acks what was not sent", n.ask(T(16, 1020, s + 99))
    yield "an old one", n.ask(T(16, 900, s))
    yield "keeps it alive", n.ask(T(16, 1019, s))
    c.shutdown(socket.SHUT_WR)
    yield "it ends", n.ask()
    yield "heard the end", n.ask(T(16, 1020, s + 1))
    yield "says after that", n.ask(T(24, 1020, s + 1, b"still")) + [c.recv(100).decode()]
    yield "ends too", n.ask(T(17, 1025, s + 1)) + [len(c.recv(100))]
    yield "after the end", n.ask(T(16, 1026, s + 1)) + n.ask(T(24, 1026, s + 1, b"dead"))

    _, c, s = begin(2001)
    n.ask(T(16, 1001, s, own=2001))
    yield "the guest ends first", n.ask(T(17, 1001, s, own=2001)) + [len(c.recv(9))]
    c.send(b"last")
    yield "and hears", n.ask()
    c.close()
    yield "and the other ends", n.ask(T(16, 1002, s + 4, own=2001)) + n.ask(T(16, 1002, s + 5, own=2001))

    _, c, s = begin(2002)
    n.ask(T(16, 1001, s, own=2002))
    yield "the guest breaks", n.ask(T(4, 1001, s, own=2002))
    try:
        yield "and it is seen", [len(c.recv(9))]
    except OSError as e:
        yield "and it is seen", [type(e).__name__]

    _, c, s = begin(2003)
    n.ask(T(16, 1001, s, own=2003))
    c.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    c.close()
    yield "the other breaks", n.ask(wait=0.5)

    _, c, s = begin(2004, window=1000)
    n.ask(T(16, 1001, s, own=2004, window=1000))
    c.send(b"w" * 3000)
    yield "a window of 1000", n.ask()
    yield "a window of 0", n.ask(T(16, 1001, s + 1000, own=2004, window=0))
    yield "a window again", n.ask(T(16, 1001, s + 1000, own=2004, window=1500))

    _, c, s = begin(2005, SIZE + b"\1\3\3\7\4\2\1\1")
    yield "with scale and pieces", _
    _, c, s = begin(2006, SIZE + b"\1\1\x08\x0a\0\0\0\1\0\0\0\0")
    yield "with times", _
    _, c, s = begin(2007, b"")
    yield "without size", _
    n.ask(T(16, 1001, s, own=2007))
    c.send(b"q" * 2000)
    yield "without size, much", n.ask()
    _, c, s = begin(2008, b"\2\4\0\x10")
    yield "a size of 16", _
    _, c, s = begin(2009, b"\2\4\xff\xff")
    yield "a size of 65535", _
    n.ask(T(16, 1001, s, own=2009))
    c.send(b"q" * 4000)
    yield "a size of 65535, much", n.ask()

    yield "nobody there", n.ask(T(2, 1000, 0, own=2010, port=9, options=SIZE), wait=0.5)
    yield "no call", n.ask(T(16, 1000, 5, own=2011)) + n.ask(T(24, 1000, 5, b"abc", own=2012)) + n.ask(T(4, 1000, 5, own=2013)) + n.ask(T(1, 1000, 5, own=2014)) + n.ask(T(18, 1000, 5, own=2015)) + n.ask(T(0, 1000, 5, own=2016))
    yield "calls with words", n.ask(T(2, 1000, 0, b"early", own=2017), wait=0.5)
    out.take()
    a = n.ask(T(2, 1000, 0, own=2018, options=SIZE), wait=0.5)
    out.take()
    yield "calls twice", a + n.ask(T(2, 1000, 0, own=2018, options=SIZE), wait=0.5)
    bad = bytearray(T(2, 1000, 0, own=2019))
    bad[-3] ^= 1
    yield "a bad sum", n.ask(bytes(bad))
    # How long until it says again what nobody heard.
    _, c, s = begin(2020)
    n.ask(T(16, 1001, s, own=2020))
    c.send(b"r")
    at, times = time.monotonic(), []
    while time.monotonic() - at < 12:
        if n.one(1.0) is not None:
            times.append(round(time.monotonic() - at, 1))
    yield "times", times


def fwd_cases(n, tport, uport):
    yield "info", n.hmp("info usernet")
    c = socket.create_connection(("127.0.0.1", tport), 2)
    yield "a call before it is known", n.ask(wait=1.5)
    yield "it is known", n.ask(arp(HOST), wait=1.5)
    a = n.ask(arp(GUEST, by=GUEST), wait=1.5)
    yield "known by itself", a
    c2 = socket.create_connection(("127.0.0.1", tport), 2)
    a = n.ask(wait=0.5)
    yield "a call", a
    call = next((f for f in a if f.get("flags") == "S"), None)
    if call:
        port = int(call["tcp"].split(">")[0])
        to = call["ip"].split(">")[0]
        n.ask(tcp(18, 5000, call["seq"] + 1, to, port, own=22, options=SIZE))
        c2.send(b"in")
        yield "says", n.ask()
        n.ask(tcp(24, 5001, call["seq"] + 3, to, port, b"out", own=22))
        c2.settimeout(2)
        yield "heard", [c2.recv(9).decode()]
        yield "info with it", re.sub(r"\d+", "N", n.hmp("info usernet"))
        yield "refused", n.ask(tcp(4, 5004, call["seq"] + 3, to, port, own=22))
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    u.sendto(b"dgram", ("127.0.0.1", uport))
    a = n.ask()
    yield "a datagram", [{**f, "udp": f.get("udp", "").split(">")[-1]} for f in a]
    if a and "udp" in a[0]:
        n.ask(udp(b"back", a[0]["ip"].split(">")[0], int(a[0]["udp"].split(">")[0]), own=5353))
        u.settimeout(2)
        yield "its answer", [u.recv(99).decode()]
    for line in ("hostfwd_add tcp::0-:80", "hostfwd_add u tcp:127.0.0.1:0-10.0.2.15:80", "hostfwd_add x tcp::1-:80", "hostfwd_add d tcp::1-:80", "hostfwd_add foo::1-:80", "hostfwd_add tcp:1", "hostfwd_add tcp::x-:80",
                 "hostfwd_add tcp::99999-:80", "hostfwd_add tcp::1-:0", "hostfwd_add tcp:9.9.9.9:1000-:80", "hostfwd_add tcp:x:1-:80", "hostfwd_add tcp::1-x:80", f"hostfwd_add tcp::{tport}-:80",
                 "hostfwd_remove tcp::1", f"hostfwd_remove tcp:127.0.0.1:{tport}", f"hostfwd_remove tcp:127.0.0.1:{tport}", "hostfwd_remove x", "hostfwd_remove u udp::9", "hostfwd_remove x tcp::1"):
        yield re.sub(r"\d{5}", "N", line), re.sub(r"\d{5}", "N", str(n.hmp(line)))


def tftp(name, mode=b"octet", *more, op=1):
    return struct.pack(">H", op) + name + b"\0" + mode + b"\0" + b"".join(m + b"\0" for m in more)


def tftp_cases(n):
    n.ask(arp(HOST))
    own = [3000]

    def new(data, **m):
        own[0] += 1
        return n.ask(udp(data, m.pop("to", HOST), 69, own=own[0]))

    ack = lambda b: n.ask(udp(struct.pack(">HH", 4, b), HOST, 69, own=own[0]))
    yield "a file", new(tftp(b"small"))
    yield "heard", ack(1)
    yield "with /", new(tftp(b"/small"))
    yield "a big one", new(tftp(b"big"))
    yield "its second", ack(1)
    yield "its second again", ack(1)
    yield "a wrong one", ack(9)
    yield "with options", new(tftp(b"big", b"octet", b"blksize", b"1024", b"tsize", b"0"))
    yield "heard the options", ack(0)
    yield "its second of 1024", ack(1)
    for more in ((b"blksize", b"9000"), (b"blksize", b"1"), (b"blksize", b"x"), (b"tsize", b"5"), (b"timeout", b"3"), (b"windowsize", b"4"), (b"BLKSIZE", b"600"), (b"blksize",), (b"blksize", b"512", b"windowsize", b"2")):
        yield f"with {more}", new(tftp(b"small", b"octet", *more))
    yield "that ends exactly", new(tftp(b"exact")) + ack(1) + ack(2)
    for name in (b"none", b"../small", b"sub/../../small", b"sub/inner", b"sub", b"", b"sub/..", b"./small", b"link", b"a" * 600):
        yield f"{name[:20]}", new(tftp(name))
    yield "netascii", new(tftp(b"small", b"netascii"))
    yield "OCTET", new(tftp(b"small", b"OCTET"))
    yield "to write", new(tftp(b"small", op=2))
    yield "not ended", new(b"\0\1small")
    yield "an unknown one", new(b"\0\x09abc")
    yield "an ack of nothing", new(b"\0\4\0\1")
    yield "by its name", new(tftp(b"small"), to=DNS)
    new(tftp(b"big"))
    yield "an error ends it", n.ask(udp(b"\0\5\0\0stop\0", HOST, 69, own=own[0])) + ack(1)
    many = []
    for i in range(24):
        many.append(len(new(tftp(b"big"))))
    yield "many at once", many
    own[0] = 3101 if own[0] < 3101 else own[0]


def nd(what, by="fec0::5054:ff:fe12:3456", to=None):
    a = ip6(what)
    many = socket.inet_ntop(socket.AF_INET6, bytes.fromhex("ff0200000000000000000001ff") + a[13:])
    return icmp6(135, 0, bytes(4) + a + (b"\1\1" + ME if by != "::" else b""), to or many, by, mac=b"\x33\x33" + a[12:] if not to else None)


MINE = "fec0::5054:ff:fe12:3456"


def v6_cases(n):
    yield "by itself", n.ask(wait=1.0)
    yield "routers", n.ask(icmp6(133, 0, bytes(4) + b"\1\1" + ME, "ff02::2", "fe80::5054:ff:fe12:3456", mac=b"\x33\x33\0\0\0\2"))
    yield "routers, of nobody", n.ask(icmp6(133, 0, bytes(4), "ff02::2", "::", mac=b"\x33\x33\0\0\0\2"))
    for a in ("fec0::2", "fec0::3", "fe80::2", "fec0::99", "2001:db8::1", MINE):
        yield f"who has {a}", n.ask(nd(a))
    yield "who has, of nobody", n.ask(nd("fec0::2", "::"))
    yield "who has, to it", n.ask(nd("fec0::2", to="fec0::2"))
    yield "who has, near", n.ask(nd("fec0::2", by="fe80::5054:ff:fe12:3456"))
    n.ask(icmp6(136, 0, b"\x60\0\0\0" + ip6(MINE) + b"\2\1" + ME, "fec0::2"))
    for a in ("fec0::2", "fec0::3", "fe80::2", "ff02::1", "fec0::99"):
        yield f"ping {a}", n.ask(icmp6(128, 0, b"\0\5\0\1abcdefgh", a, hops=64))
    yield "ping with a bad sum", n.ask(icmp6(128, 0, b"\0\5\0\1abcdefgh", "fec0::2")[:-1] + b"x")
    yield "few hops", n.ask(icmp6(128, 0, b"\0\5\0\1abcdefgh", "fec0::2", hops=1)) + n.ask(udp(b"x", "fec0::2", 7777, MINE, hops=1))
    yield "another protocol", n.ask(v6(47, b"abcdefgh", "fec0::2"))
    ident = b"\0\1\0\x0e\0\1\0\1\1\2\3\4" + ME
    near, all_ = "fe80::5054:ff:fe12:3456", "ff02::1:2"
    ask = lambda kind, options: udp(bytes([kind]) + b"abc" + options, all_, 547, near, 546, mac=b"\x33\x33\0\1\0\2")
    yield "dhcp information", n.ask(ask(11, ident + b"\0\6\0\6\0\x17\0\x18\0\x3b"))
    yield "dhcp information without a list", n.ask(ask(11, ident))
    yield "dhcp information without a name", n.ask(ask(11, b"\0\6\0\2\0\x17"))
    yield "dhcp boot", n.ask(ask(11, ident + b"\0\6\0\2\0\x3b"))
    yield "dhcp solicit", n.ask(ask(1, ident))
    yield "dhcp request", n.ask(ask(3, ident))
    yield "dhcp bad", n.ask(ask(11, b"\0\1\x7f\x0e\0\1"))
    out = Server(0, host="::1")
    yield "udp", n.ask(udp(b"hello", "fec0::2", out.port, MINE))
    out.say = lambda d: b"y" * 4000
    yield "udp, a big answer", n.ask(udp(b"hello", "fec0::2", out.port, MINE))
    yield "udp, nobody", n.ask(udp(b"hello", "fec0::2", 9, MINE), wait=0.5)
    yield "a name", n.ask(udp(b"who is it", "fec0::3", 53, MINE), wait=0.5)
    yield "tftp", n.ask(udp(tftp(b"small"), "fec0::2", 69, MINE))
    for name, got in tcp_cases(n, "fec0::2", MINE, "::1"):
        if name in ("calls", "says", "hears much", "nobody there", "no call", "a size of 65535, much", "without size, much"):
            yield f"tcp {name}", got


def closed_cases(n):
    out = Server(0)
    n.ask(arp(HOST))
    yield "udp", n.ask(udp(b"hello", HOST, out.port))
    yield "a name", n.ask(udp(b"who is it", DNS, 53), wait=0.5)
    yield "ping", n.ask(ping(HOST)) + n.ask(ping(DNS)) + n.ask(ping("127.0.0.1"))
    yield "dhcp", n.ask(bootp(1))
    yield "tftp", n.ask(udp(tftp(b"small"), HOST, 69))
    for to, port in ((HOST, out.port), (DNS, 53), ("1.2.3.4", 80), ("10.0.2.100", 80), ("10.0.2.100", 81)):
        yield f"tcp {to}", n.ask(tcp(2, 1000, 0, to, port, options=SIZE), wait=0.5)
    yield "udp6", n.ask(udp(b"hello", "fec0::2", out.port, MINE))
    yield "ping6", n.ask(icmp6(128, 0, b"\0\5\0\1abcdefgh", "fec0::2"))
    yield "tcp6", n.ask(tcp(2, 1000, 0, "fec0::2", out.port, options=SIZE, by=MINE), wait=0.5)
    yield "routers", n.ask(icmp6(133, 0, bytes(4), "ff02::2", "fe80::5054:ff:fe12:3456", mac=b"\x33\x33\0\0\0\2"))


def guest_cases(n):
    n.ask(arp("10.0.2.100"))
    for port in (80, 81):
        a = n.ask(tcp(2, 1000, 0, "10.0.2.100", port, options=SIZE), wait=0.5)
        yield f"{port}: calls", a
        if a:
            s = a[0]["seq"] + 1
            yield f"{port}: says", n.ask(tcp(24, 1001, s, "10.0.2.100", port, b"hello\n"), wait=0.5)
            yield f"{port}: ends", n.ask(tcp(17, 1007, s, "10.0.2.100", port), wait=0.5)
        a = n.ask(tcp(2, 1000, 0, "10.0.2.100", port, own=2001, options=SIZE), wait=0.5)
        yield f"{port}: calls again", a
    yield "another port", n.ask(tcp(2, 1000, 0, "10.0.2.100", 82, options=SIZE), wait=0.5)
    yield "who has it", n.ask(arp("10.0.2.100"))
    yield "info", re.sub(r"\d{5}", "N", str(n.hmp("info usernet")))


WRONG = ["net=x", "net=10.0.0.0/99", "net=10.0.0.0/8x", "net=10.0.0.0/255.0.0.0", "net=192.168.5.0", "net=172.20.0.0", "net=9.0.0.0", "net=230.0.0.0", "host=1.1.1.1", "dns=1.1.1.1", "dns=1.1.1.1,restrict=on", "dns=10.0.2.2", "dhcpstart=1.1.1.1",
         "dhcpstart=10.0.2.3", "host=x", "dns=x", "dhcpstart=x", "smbserver=x", "ipv4=off,net=10.0.0.0/8", "ipv6=off,ipv6-prefix=fec0::", "ipv4=off,ipv6=off", "ipv4=off", "ipv6=off", "ipv4=on", "ipv6=on", "ipv6-prefix=x", "ipv6-prefixlen=127",
         "ipv6-prefixlen=48", "ipv6-host=x", "ipv6-host=1::1", "ipv6-dns=x", "ipv6-dns=1::1,restrict=on", "domainname=", "hostname=" + "a" * 256, "domainname=" + "a" * 256, "tftp-server-name=" + "a" * 256, "hostfwd=x", "hostfwd=tcp:", "hostfwd=x::1-:2",
         "hostfwd=tcp::1", "hostfwd=tcp::1-2", "hostfwd=tcp::70000-:2", "hostfwd=tcp::1-:0", "hostfwd=tcp:x:1-:2", "hostfwd=tcp:9.9.9.9:1000-:2", "guestfwd=x", "guestfwd=tcp:10.0.2.100", "guestfwd=tcp:10.0.2.100:80-x", "guestfwd=tcp:1.1.1.1:80-cmd:cat",
         "guestfwd=tcp:10.0.2.2:80-cmd:cat", "guestfwd=tcp:10.0.2.100:80-cmd:cat,guestfwd=tcp:10.0.2.100:80-cmd:cat", "guestfwd=tcp::80-cmd:cat", "guestfwd=udp:10.0.2.100:80-cmd:cat", "smb=/none", "smb=/tmp", "tftp=/none", "restrict=x", "nothing=1",
         "dnssearch=" + "a" * 300, "bootfile=x", "ip=10.0.5.0", "hostfwd=tcp:127.0.0.1:0x5000-:0x50"]


def all_cases(program, d):
    out = {}

    def take(name, call, user="", more=(), *given):
        with Net(program, user, more) as n:
            if not n.ok:
                out[name] = {"none": n.said()}
                return
            got, at = {}, time.monotonic()
            try:
                for what, a in call(n, *given):
                    got[what] = a
            except Exception as e:
                got["failed"] = f"{type(e).__name__}: {e}"
            got["ended"], got["said"] = n.p.poll(), n.said()
            out[name] = got
            print(f"{os.path.basename(program)}: {name}, {len(got)} cases, {time.monotonic() - at:.0f} s, {got.get('failed', 'whole')}", flush=True)

    take("dhcp", dhcp_cases)
    take("dhcp with names", dhcp_cases, "hostname=guest,domainname=inside.test,dnssearch=a.inside.test,dnssearch=b.inside.test,dnssearch=other.test,bootfile=boot/pxe.0,tftp-server-name=here.test")
    take("dhcp of another net", dhcp_cases, "net=192.168.76.0/24,host=192.168.76.9,dhcpstart=192.168.76.200,dns=192.168.76.4")
    take("dhcp with tftp", dhcp_cases, f"tftp={d}/tftp,bootfile=small")
    take("arp", arp_cases)
    take("ip", ip_cases)
    take("udp", udp_cases)
    take("tcp", tcp_cases)
    take("tftp", tftp_cases, f"tftp={d}/tftp")
    take("ip 6", v6_cases, f"tftp={d}/tftp,bootfile=small")
    take("ip 6 with names", v6_cases, "ipv6-prefix=fec0::,ipv6-host=fec0::7,ipv6-dns=fec0::8,dnssearch=a.test,dnssearch=b.test")
    take("only ip 6", v6_cases, "ipv4=off")
    take("closed", closed_cases, "restrict=on,guestfwd=tcp:10.0.2.100:80-cmd:cat")
    take("inside", guest_cases, "guestfwd=tcp:10.0.2.100:80-cmd:cat,guestfwd=tcp:10.0.2.100:81-chardev:c", ["-chardev", f"file,id=c,path={d}/heard"])
    ports = [socket.create_server(("127.0.0.1", 0)) for _ in range(2)]
    a, b = (p.getsockname()[1] for p in ports)
    [p.close() for p in ports]
    take("ports", fwd_cases, f"hostfwd=tcp:127.0.0.1:{a}-:22,hostfwd=udp:127.0.0.1:{b}-:5353", (), a, b)
    wrong = {}
    for w in WRONG:
        with Net(program, w) as n:
            wrong[w[:60]] = [n.hmp("info network") if n.ok else "it does not begin", n.said()]
    out["wrong"] = wrong
    return out


def same(a, b, where=""):
    """What is not the same in both, but for the numbers that are not of what is asked."""
    if isinstance(a, dict) and isinstance(b, dict):
        moved = "seq" in a and "seq" in b and "tcp" in a
        for k in sorted(a.keys() | b.keys()):
            if not (moved and k in ("seq", "tcp")):
                yield from same(a.get(k), b.get(k), f"{where}/{k}")
    elif isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (x, y) in enumerate(zip(a, b)):
            yield from same(x, y, f"{where}/{i}")
    elif a != b:
        yield f"{where}: {str(a)[:300]} | {str(b)[:300]}"


def main():
    to, *programs = sys.argv[1:]
    with open("/etc/resolv.conf", "w") as f:
        f.write("nameserver 127.0.0.1\n")
    names = Server(53, lambda d: b"[" + d + b"]")
    done = []
    with tempfile.TemporaryDirectory() as d:
        os.makedirs(f"{d}/tftp/sub")
        for name, data in (("small", b"a small file\n"), ("big", bytes(i // 512 & 255 for i in range(5000))), ("exact", b"e" * 512), ("sub/inner", b"inner\n")):
            with open(f"{d}/tftp/{name}", "wb") as f:
                f.write(data)
        os.symlink("/etc/passwd", f"{d}/tftp/link")
        os.chmod(d, 0o755)
        for i, p in enumerate(programs):
            done.append(all_cases(p, d))
            with open(f"{to}/{i}.json", "w") as f:
                f.write(json.dumps(done[-1], indent=1).replace(d, "DIR"))
    if len(done) == 2:
        lines = list(same(*done))
        print("\n".join(lines[:200]))
        print(f"{len(lines)} things are not the same")
        sys.exit(bool(lines))


if __name__ == "__main__":
    main()
