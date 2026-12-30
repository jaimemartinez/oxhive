#!/usr/bin/env python3
"""What the installer decides, without a drive: python3 packaging/iso/test_install.py"""
import ast, errno, json, os, re, subprocess, sys, tempfile, time, unittest, unittest.mock

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import install as i
import repair
import spanish
import talk
import thin
import trial
import zones

GB = 10**9
HASH = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$aGFzaGhhc2hoYXNo"
CARDS = [i.Card("eth0", "02:00:00:00:00:01", "", True), i.Card("eth1", "02:00:00:00:00:02", "", False)]


def drive(serial="S1", holds=(), refused="", size=100 * GB, bus="sata", **more):
    return i.Drive("/dev/x" + serial, size, "EXAMPLE", serial, bus, holds, refused, **more)


def text(**change):
    v = {"name": '"node1"', "password_hash": f"'{HASH}'", "drives": '["S1"]', "erase": None, "timezone": '"Europe/Madrid"', "network": 'address = "dhcp"', "top": ""} | change
    top = "\n".join(f"{k} = {x}" for k, x in v.items() if x is not None and k not in ("network", "top"))
    return f"{top}\n{v['top']}\n[network]\n{v['network']}\n"


def disk(**more):
    return {"path": "/dev/sda", "size": 100 * GB, "model": "EXAMPLE ", "serial": "S1", "type": "disk", "ro": False, "mountpoints": [None]} | more


class Answers(unittest.TestCase):
    def refused(self, why, t, drives=None):
        with self.assertRaises(i.Stop) as e:
            i.from_file(t, [drive()] if drives is None else drives, CARDS)
        self.assertIn(why, str(e.exception))

    def test_whole(self):
        p = i.from_file(text(), [drive("S2"), drive()], CARDS)
        self.assertEqual((p.name, p.drives[0].serial, p.mac, p.address, p.reboot), ("node1", "S1", "02:00:00:00:00:01", "dhcp", True))
        fixed = 'mac = "02:00:00:00:00:02"\naddress = "192.0.2.10/24"\ngateway = "192.0.2.1"\ndns = ["192.0.2.53"]'
        p = i.from_file(text(network=fixed), [drive()], CARDS)
        self.assertIn("Address=192.0.2.10/24\nGateway=192.0.2.1\nDNS=192.0.2.53\n", i.network(p))
        self.assertIn("PermanentMACAddress=02:00:00:00:00:02", i.network(p))
        # Neither the summary nor an error can say what they are.
        self.assertNotIn(HASH, p.text() + repr(p))

    def test_drive(self):
        self.refused("no drive with the serial number S1", text(), [drive("S2")])
        self.refused("There are: none", text(), [])
        self.refused("2 drives", text(), [drive(), drive()])
        self.refused("cannot be used: it is in use", text(erase="true"), [drive(refused="it is in use")])
        self.refused("is not empty: it has LVM", text(), [drive(holds=("LVM",))])
        i.from_file(text(erase="true"), [drive(holds=("LVM",))], CARDS)
        self.refused("of two for a mirror", text(drives='["S1", "S2", "S3"]'))
        self.refused("of two for a mirror", text(drives="[]"))
        # Without a serial number an empty text would fit it.
        self.refused("mirror", text(drives='[""]'), [drive("")])

    def test_two_drives(self):
        two = text(drives='["S2", "S1"]')
        p = i.from_file(two, [drive(), drive("S2")], CARDS)
        self.assertEqual([d.serial for d in p.drives], ["S2", "S1"])
        said = p.text()
        self.assertTrue("TWO drives will be ERASED" in said and "number S1" in said and "number S2" in said, said)
        self.assertIn("DOS discos", p.text().in_("es"))
        self.assertNotIn("TWO", i.from_file(text(), [drive()], CARDS).text())
        self.refused("same drive twice", text(drives='["S1", "S1"]'))
        self.refused("no drive with the serial number S2", two, [drive()])
        self.refused("S1 is not empty", two, [drive(holds=("LVM",)), drive("S2")])
        self.refused("cannot be a mirror: its sectors are of 512 bytes, and those of the other one of 4096", two, [drive(), drive("S2", sector=4096)])
        self.refused("cannot be a mirror: it is the same drive", two, [drive(world="0x5000"), drive("S2", world="0x5000")])
        self.refused("USB", two, [drive(bus="usb"), drive("S2")])
        # One of another size, or connected in another way, only if somebody asks for it.
        i.from_file(two, [drive(), drive("S2", size=300 * GB, bus="nvme")], CARDS)

    def test_which_two_are_recommended(self):
        a = drive()
        self.assertTrue(i.alike(a, drive("S2")) and i.alike(a, drive("S2", size=99_100_000_000)))
        for other in (drive("S2", size=98 * GB), drive("S2", bus="nvme"), drive("S2", sector=4096), drive("S2", refused="it is in use"), drive("S2", doubt=True), a):
            self.assertFalse(i.alike(a, other), other)
        self.assertFalse(i.alike(drive(bus="usb"), drive("S2", bus="usb")))
        self.assertEqual((i.unused(a, drive("S2", size=99_100_000_000)), i.unused(a, drive("S2", size=300 * GB))), ("", "200 GB"))

    def test_room_for_another_drive_later(self):
        for size in (i.SMALLEST, 100 * GB, 500_107_862_016, 4000 * GB, 30_000 * GB):
            d = drive(size=size)
            n = i.half((d, drive("S2", size=size * 3)))
            self.assertEqual(n, i.half((d,)), "the smaller one says it")
            # What is not used is at least what two drives of the same size on paper can differ in.
            left = size - (n + i.START + 4) * i.MIB
            self.assertTrue(min(size // 100, 8 * i.GIB) <= left <= min(size // 100, 8 * i.GIB) + i.MIB, (size, left))

    def test_words(self):
        self.refused("not known: colour", text(top='colour = "red"'))
        self.refused("network.vlan", text(network='address = "dhcp"\nvlan = 3'))
        self.refused("lacks 'password_hash'", text(password_hash=None))
        self.refused("not the hash", text(password_hash='"in clear 123"'))
        self.refused("not the hash", text(top='root_password_hash = "in clear 123"'))
        i.from_file(text(top="root_password_hash = '$y$j9T$abcdefgh$" + "a" * 43 + "'"), [drive()], CARDS)
        self.refused("has to be a", text(erase='"yes"'))
        self.refused("language 'xx'", text(top='language = "xx"'))
        self.refused("keyboard", text(top='keyboard = "xx"'))
        self.refused("not understood", "name = ")
        self.refused("lacks 'network'", "name = 'a'")
        for bad in ("Node", "-a", "a b", "a" * 64, "", "a\\nb"):
            self.refused("cannot be the name", text(name=f'"{bad}"'))

    def test_time_zone(self):
        self.refused("lacks 'timezone'", text(timezone=None))
        for bad in ("", "Madrid", "europe/madrid", "../../etc/passwd", "/etc/passwd", "posixrules", "EST", "Europe"):
            self.refused("write it like Europe/Madrid, or UTC", text(timezone=f'"{bad}"'))
        for z, said in {"UTC": "Time zone: UTC\n", "Asia/Kolkata": "Time zone: Kolkata (Asia/Kolkata, UTC+5:30)\n"}.items():
            p = i.from_file(text(timezone=f'"{z}"'), [drive()], CARDS)
            self.assertEqual(p.zone, z)
            self.assertIn(said, i.t(p.text()))

    def test_spanish(self):
        self.addCleanup(setattr, i, "LANG", "en")
        i.from_file(text(top='language = "es"'), [drive()], CARDS)
        with self.assertRaises(i.Stop) as e:
            i.from_file(text(erase="true", drives='["S9"]', top='language = "es"'), [], CARDS)
        self.assertEqual(i.t(e.exception.said), "No hay ningún disco con el número de serie S9. Hay: ninguno")
        # What it carries is said in Spanish too, and is never a template.
        said = i.Said("{what} called {label!r}", what=i.Said("a file system {kind}", kind="ext4"), label="{x}")
        self.assertEqual(i.t(said), "un sistema de archivos ext4 con el nombre '{x}'")
        self.assertEqual(i.t(i.Size(1.5e12)), "1,5 TB")

    def test_every_text_is_translated(self):
        used = set()
        for f in ("install", "repair", "talk"):
            with open(os.path.join(os.path.dirname(i.__file__), f + ".py"), encoding="utf8") as x:
                tree = ast.parse(x.read())
            for n in ast.walk(tree):
                name = isinstance(n, ast.Call) and getattr(n.func, "id", getattr(n.func, "attr", ""))
                if name in ("Said", "Stop", "bad") and n.args:
                    if isinstance(n.args[0], ast.Constant):
                        used.add(n.args[0].value)
                    else:
                        self.assertEqual(ast.unparse(n.args[0]), "template", "a text that is made while it runs cannot be translated")
        self.assertEqual(used - set(spanish.ES), set())
        self.assertEqual(set(spanish.ES) - used, set())
        for a, b in spanish.ES.items():
            self.assertEqual(sorted(re.findall(r"{[^}]*}", a)), sorted(re.findall(r"{[^}]*}", b)), a)
            self.assertNotRegex(b, "[ÁÍÓÚ]", "the console does not have it")

    def test_network(self):
        for why, net in {
            "lacks its prefix": 'address = "192.0.2.10"',
            "whole network": 'address = "192.0.2.0/24"',
            "gateway": 'address = "192.0.2.10/24"\ngateway = "198.51.100.1"',
            "not right": 'address = "192.0.2.300/24"',
            "with dhcp": 'address = "dhcp"\ngateway = "192.0.2.1"',
            "no network card": 'address = "dhcp"\nmac = "02:00:00:00:00:09"',
        }.items():
            self.refused(why, text(network=net))
        with self.assertRaises(i.Stop):
            i.from_file(text(), [drive()], [CARDS[0], CARDS[0]])


class Drives(unittest.TestCase):
    def test_judge(self):
        self.assertEqual((i.judge(disk(), set(), True).refused, i.judge(disk(), set(), True).holds), ("", ()))
        # The image on a USB drive: what is mounted can be the drive or a part of it.
        part = {"path": "/dev/sda1", "size": GB, "fstype": "iso9660", "label": "OXHIVE_INSTALL", "mountpoints": [None]}
        for at in ("/dev/sda", "/dev/sda1"):
            self.assertIn("started from it", i.judge(disk(children=[part]), {at}, False).refused)
        self.assertIn("in use", i.judge(disk(children=[part | {"mountpoints": ["/mnt"]}]), set(), False).refused)
        self.assertIn("too small", i.judge(disk(size=GB), set(), True).refused)
        self.assertIn("read", i.judge(disk(ro=True), set(), True).refused)
        large = disk(**{"log-sec": 4096})
        self.assertEqual((i.judge(large, set(), True, uefi=True).refused, i.judge(disk(**{"log-sec": 512}), set(), True, uefi=False).refused), ("", ""))
        self.assertIn("4096", i.judge(large, set(), True, uefi=False).refused)

    def test_which_one_is_the_installer(self):
        """By what it has, whatever the system says of where it is mounted; and if nothing says it, a person has to."""
        def iso(path, name, at=0):
            head = bytearray(2048)
            head[:6], head[158:162], head[166:170] = b"\x01CD001", (20).to_bytes(4, "little"), (2048).to_bytes(4, "little")
            with open(path, "wb") as f:
                f.truncate(1 << 20)
                f.seek(at + 32768)
                f.write(head)
                f.seek(at + 20 * 2048)
                f.write(b"boot NM " + name + b" pool")
        with tempfile.TemporaryDirectory() as d:
            this, old, empty = (f"{d}/{n}" for n in ("this", "old", "empty"))
            iso(this, b"live-0123456789ab")
            iso(old, b"live-ffffffffffff")
            open(empty, "wb").close()
            node = lambda p, **more: disk(path=p, **more)
            known = lambda all_, medium: i.started_from(all_, medium, None, "live-0123456789ab")
            self.assertEqual([i.has_image(p, "live-0123456789ab") for p in (this, old, empty, d + "/none")], [True, False, False, False])
            for medium in (None, "/dev/loop0", "overlay", empty):
                self.assertIn(this, known([node(old), node(empty), node(this)], medium))
            # Only a part of it has it.
            self.assertIn(this, known([node(empty, children=[{"path": this}])], None))
            self.assertIn(empty, known([node(old), node(empty)], empty))
            for medium in (None, "/dev/loop0", "overlay"):
                self.assertIsNone(known([node(old), node(empty), node("/dev/loop0", type="loop")], medium))
        sure, doubt = i.judge(disk(), set(), True), i.judge(disk(), None, True)
        self.assertEqual((sure.refused, sure.asks_for(), doubt.refused, doubt.asks_for()), ("", None, "", "whole"))
        self.assertIn("not known", doubt.holds[0])
        long = i.judge(disk(serial="EX1234567"), None, False)
        self.assertEqual([long.accepts(w) for w in ("", "4567", "ex1234567", " EX1234567 ")], [False, False, False, True])
        self.assertIn("not known", i.judge(disk(serial=""), None, True).refused)
        self.assertIn("too small", i.judge(disk(size=GB), None, True).refused)
        self.assertEqual(talk.drive(long)["asks_for"], "whole")

    def test_waits_for_the_one_that_is_named(self):
        """The controller of a server finds its drives while the system goes on."""
        late = iter([[drive("S2")], [drive("S2"), drive()]])
        with unittest.mock.patch.object(i.time, "sleep"):
            self.assertEqual(len(i.named(text(), lambda: next(late))), 2)
        self.assertEqual(i.named(text(), lambda: [], patience=0), [])
        self.assertEqual(i.named("no", lambda: [], patience=0), [])

    def test_one_that_cannot_be_read(self):
        self.assertIsNone(i.is_blank("/dev/none", GB))
        self.assertIn("cannot be read", i.judge(disk(), set(), None).refused)

    def test_holds(self):
        lvm = {"path": "/dev/sda1", "size": GB, "fstype": "LVM2_member", "children": [{"path": "/dev/mapper/a", "size": GB, "fstype": "ext4", "label": "data"}]}
        self.assertEqual(i.holds(disk(pttype="gpt", children=[lvm, {"path": "/dev/sda2", "size": GB}]), False), ("part of a group of LVM", "a file system ext4 called 'data'", "a partition of 1 GB"))
        self.assertEqual(i.holds(disk(pttype="dos"), False), ("an empty partition table",))
        self.assertEqual(i.holds(disk(), False), ("something that is not recognised",))

    def test_parts(self):
        d = disk(children=[{"path": "/dev/sda1", "size": 480 * GB, "fstype": "ntfs", "label": "Windows"}, {"path": "/dev/sda2", "size": GB}])
        self.assertEqual([(p.size, p.what) for p in i.parts(d)], [(480 * GB, "a file system of Windows called 'Windows'"), (GB, "not recognised")])
        self.assertEqual([p.size for p in i.parts(disk(fstype="ext4"))], [100 * GB])
        self.assertEqual(i.parts(disk()), ())

    @unittest.skipUnless(sys.platform == "linux", "it needs links and permissions")
    def test_kernel(self):
        with tempfile.TemporaryDirectory() as d:
            a, b = d + "/a", d + "/b"
            os.mkdir(a), os.mkdir(b)
            put = lambda p, what: open(p, "wb").write(what)
            go = lambda: i.kernel(a, b, forget=lambda: None)
            with self.assertRaisesRegex(i.Stop, "cannot be read"):
                go()
            put(a + "/vmlinuz-6.1", b"kernel" * 1000), put(a + "/initrd.img-6.1", b"first")
            os.chmod(a + "/vmlinuz-6.1", 0o640)
            go()
            self.assertEqual((sorted(os.listdir(b)), open(b + "/vmlinuz-6.1", "rb").read()), (["initrd.img-6.1", "vmlinuz-6.1"], b"kernel" * 1000))
            if os.name == "posix":
                self.assertEqual(os.stat(b + "/vmlinuz-6.1").st_mode & 0o777, 0o644)
            # A drive that keeps something else.
            with self.assertRaisesRegex(i.Stop, "is not the same"):
                i.kernel(a, b, forget=lambda: put(b + "/vmlinuz-6.1", b"kerneL" * 1000))
            with self.assertRaisesRegex(i.Stop, "did not keep"):
                i.kernel(a, d + "/none", forget=lambda: None)
            put(a + "/vmlinuz-6.2", b"")
            with self.assertRaisesRegex(i.Stop, "cannot be read"):
                go()

    def test_compare(self):
        with tempfile.TemporaryDirectory() as d:
            a, b, heard = d + "/a", d + "/b", []
            file, link = b + "/x/f", b + "/x/l"

            def fill(at):
                with open(at + "/x/f", "wb") as f:
                    f.write(b"1" * (3 << 20))
                os.symlink("f", at + "/x/l")

            for at in (a, b):
                os.makedirs(at + "/x")
                fill(at)
            same = lambda: i.compare(a, b, lambda *s: heard.append(s), forget=lambda: None)
            same()
            self.assertEqual(heard[-1], ("check", 3 << 20, 3 << 20))
            with open(b + "/more", "w"):
                pass
            same()

            def one_byte():
                with open(file, "r+b") as f:
                    f.seek(2 << 20)
                    f.write(b"2")

            def other_link():
                os.remove(link)
                os.symlink("g", link)

            for harm in (one_byte, other_link, lambda: os.truncate(file, 5), lambda: os.chmod(file, 0o600), lambda: os.remove(file)):
                harm()
                with self.assertRaises(i.Stop):
                    same()
                for p in (file, link):
                    if os.path.lexists(p):
                        os.remove(p)
                fill(b)
                same()
            # An image without capabilities answers so, and it is not a difference. If the drive has some, it is.
            real = i.os.listxattr

            def none_in(root):
                def f(p, **k):
                    if p.startswith(root):
                        raise OSError(errno.ENOTSUP, "Operation not supported", p)
                    return real(p, **k)
                return f

            with unittest.mock.patch.object(i.os, "listxattr", none_in(a)):
                same()
                os.setxattr(file, "user.x", b"1")
                self.assertIn("is not the same", self.stops(same))
                os.removexattr(file, "user.x")
            os.setxattr(a + "/x/f", "user.x", b"1")
            self.assertIn("is not the same", self.stops(same))
            os.removexattr(a + "/x/f", "user.x")
            # Which of the two cannot be read is told.
            for root, words in ((a, "What this installer started from cannot be read: /x/f"), (b, "The drive did not keep what was written to it: /x/f")):
                for call in ("listxattr", "lstat"):
                    whole = getattr(i.os, call)

                    def broken(p, *x, **k):
                        if p == root + "/x/f":
                            raise OSError(errno.EIO, "Input/output error", p)
                        return whole(p, *x, **k)

                    with unittest.mock.patch.object(i.os, call, broken):
                        self.assertIn(words, self.stops(same))
            # A folder that cannot be listed is not an empty one.
            whole_ = i.os.scandir

            def unlisted(p):
                if p == a + "/x":
                    raise OSError(errno.EIO, "Input/output error", p)
                return whole_(p)

            with unittest.mock.patch.object(i.os, "scandir", unlisted):
                self.assertIn("What this installer started from cannot be read: /x:", self.stops(same))

    def stops(self, what):
        with self.assertRaises(i.Stop) as e:
            what()
        return str(e.exception)

    def test_keeps(self):
        with tempfile.TemporaryDirectory() as d:
            p, n = os.path.join(d, "x"), 300 << 20

            def lies(f, at=0):
                """What is there when it is read again."""
                with open(p, "wb") as x:
                    x.truncate(n)

                def between():
                    with open(p, "r+b") as x:
                        f(x)
                with self.assertRaises(i.Stop) as e:
                    i.keeps(p, n, between)
                self.assertIn("300 MB" if n % 10**6 == 0 else "315 MB", str(e.exception))

            with open(p, "wb") as x:
                x.truncate(n)
            i.keeps(p, n, lambda: None)
            # It has less than it says, and what is written beyond is lost, or goes over what was before.
            lies(lambda x: (x.truncate(200 << 20), x.truncate(n)))

            def around(x):
                x.seek(256 << 20)
                beyond = x.read()
                x.seek(0)
                x.write(beyond)
            lies(around)

            def other(x):
                """Whatever there was, as what is written is chosen by chance."""
                x.seek(n - 1)
                last = x.read(1)[0]
                x.seek(n - 1)
                x.write(bytes([last ^ 1]))
            lies(other)
            with self.assertRaisesRegex(i.Stop, "cannot be written"):
                i.keeps(d + "/none/x", n, lambda: None)

    def test_what_was_made(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(d + "/etc/a")
            for f in ("etc/a/one", "etc/two"):
                with open(f"{d}/{f}", "w") as x:
                    x.write(f)
            now = lambda: i.digests(d, ("etc",))
            made = now()
            self.assertEqual({p.replace(os.sep, "/") for p in made}, {"/etc/a/one", "/etc/two"})
            i.same_as(made, now)
            with open(d + "/etc/two", "w") as x:
                x.write("etc/twO")
            self.assertIn("two is not the same", self.stops(lambda: i.same_as(made, now)))
            os.remove(d + "/etc/two")
            self.assertIn("two is not the same", self.stops(lambda: i.same_as(made, now)))
            self.assertIn("did not keep", self.stops(lambda: i.same_as(made, lambda: i.digests(d, ("etc", "gone")))))

    def test_blank(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "x")
            n = 80 << 20
            with open(p, "wb") as f:
                f.truncate(n)
            self.assertTrue(i.is_blank(p, n))
            for at in (0, n // 2 + 5, n - 1):
                with open(p, "r+b") as f:
                    f.seek(at)
                    f.write(b"x")
                self.assertFalse(i.is_blank(p, n), at)
                with open(p, "r+b") as f:
                    f.seek(at)
                    f.write(b"\0")
            # One that cannot be read is never called empty.
            self.assertFalse(i.is_blank(os.path.join(d, "missing"), n))

    def test_names_of_parts(self):
        self.assertEqual([i.part(d, 2) for d in ("/dev/sda", "/dev/nvme0n1", "/dev/mmcblk0")], ["/dev/sda2", "/dev/nvme0n1p2", "/dev/mmcblk0p2"])


@unittest.skipUnless(sys.platform == "linux", "it is a program of the shell")
class Console(unittest.TestCase):
    """What the console of a node shows, with an `ip` that says what we want."""

    def shows(self, *addresses, findmnt="exit 1"):
        with tempfile.TemporaryDirectory() as d:
            for name, text in {"ip": "".join(f"echo '{n + 2}: {card} {kind} {a} scope global'\n" for n, (card, kind, a) in enumerate(addresses)), "agetty": "", "findmnt": findmnt, "openssl": "echo sha256 Fingerprint=" + ":".join(["AB"] * 32)}.items():
                with open(f"{d}/{name}", "w") as f:
                    f.write("#!/bin/sh\n" + text)
                os.chmod(f"{d}/{name}", 0o755)
            p = subprocess.Popen(["sh", os.path.join(os.path.dirname(i.__file__), "../screen/oxhive-screen"), f"{d}/x/issue", f"{d}/told/oxhive"], env={"PATH": f"{d}:/usr/bin:/bin"}, start_new_session=True)
            try:
                end = time.time() + 10
                while not os.path.exists(f"{d}/x/issue") and time.time() < end:
                    time.sleep(0.05)
                with open(f"{d}/x/issue") as f:
                    text = f.read()
                # It writes it just after the other one.
                time.sleep(0.5)
                self.assertEqual(os.path.exists(f"{d}/told/oxhive"), "is not mounted" in text)
                return text
            finally:
                os.killpg(p.pid, 9)
                p.wait()

    def test_addresses(self):
        text = self.shows(("eth0", "inet", "192.0.2.10/24"), ("eth0", "inet6", "2001:db8::1/64"), ("tap3", "inet", "198.51.100.1/24"))
        self.assertIn("  https://192.0.2.10:8443\n  https://[2001:db8::1]:8443\n", text)
        self.assertNotIn("198.51.100.1", text)
        self.assertEqual(re.sub(r"\s", "", text).count("AB:"), 31)

    def test_without_an_address(self):
        self.assertIn("has no address on the network", self.shows())

    def test_without_the_volume_of_the_machines(self):
        one = ("eth0", "inet", "192.0.2.10/24")
        text = self.shows(one, findmnt='case "$1" in -sn*) echo UUID=0123 ;; *) exit 1 ;; esac')
        self.assertIn("is not mounted", text)
        self.assertIn("e2fsck -fn UUID=0123", text)
        self.assertIn("Address of the node: 192.0.2.10", text)
        self.assertNotIn("https://", text)
        self.assertIn("https://192.0.2.10:8443", self.shows(one, findmnt="exit 0"))


class Asks(unittest.TestCase):
    def test_a_question_is_taken_away_when_the_drives_change(self):
        with tempfile.TemporaryDirectory() as d:
            at = f"{d}/whiptail"
            with open(at, "w") as f:
                f.write("#!/bin/sh\ncase \"$*\" in *waits*) exec sleep 60 ;; esac\necho 1 >&2\n")
            os.chmod(at, 0o755)
            with unittest.mock.patch.dict(os.environ, PATH=f"{d}:{os.environ['PATH']}"), unittest.mock.patch.object(i, "asks", lambda what: None):
                began = time.time()
                self.assertIsNone(i.menu("waits", [["0", "a drive"]], until=lambda: True))
                self.assertLess(time.time() - began, 20)
                self.assertEqual(i.menu("a drive", [["1", "a drive"]], until=lambda: True), "1")
                self.assertEqual(i.menu("a drive", [["1", "a drive"]]), "1")


class AsksForDrives(unittest.TestCase):
    """What is asked in text, and with which drives it ends."""

    def pick(self, all_, *answers):
        seen, answers = [], iter(answers)

        def ask(kind, text, *more, **_):
            seen.append((kind, i.t(text), more[1:] if kind == "--menu" else more))
            if kind == "--msgbox":
                return True, ""
            v = next(answers)
            return (True, v) if v is not None else (False, "")
        with unittest.mock.patch.object(i, "ask", ask), unittest.mock.patch.object(i, "drives", lambda: list(all_)), unittest.mock.patch.object(i, "connected", dict):
            return [d.serial for d in i.ask_drives()], seen

    def test_one_as_always(self):
        got, seen = self.pick([drive()], "0")
        self.assertEqual((got, len(seen)), (["S1"], 1))
        self.assertNotIn("mirror", seen[0][1])

    def test_two(self):
        full = drive("S2", holds=("LVM",))
        got, seen = self.pick([drive(), full], "0", "0", "S2"[-4:])
        self.assertEqual(got, ["S1", "S2"])
        self.assertIn("a mirror is recommended", seen[0][1])
        self.assertIn("recommended", " ".join(seen[1][2]))
        self.assertIn("NOT empty", seen[2][1])
        self.assertEqual(self.pick([drive(), full], "0", "one")[0], ["S1"])
        # What the second one has is not lost with a wrong answer: it begins again.
        self.assertEqual(self.pick([drive(), full], "0", "0", "no", "0", "one")[0], ["S1"])
        got, seen = self.pick([drive(), drive("S2", sector=4096)], "0", "one")
        self.assertIn("Cannot go with it", seen[1][1])
        self.assertEqual([x for x in seen[1][2] if x in ("0", "1")], [])


class Places(unittest.TestCase):
    find = staticmethod(lambda text, lang="en": zones.find(text, lang))

    def test_the_names_are_of_zones_that_exist(self):
        all_ = zones.all_()
        self.assertGreater(len(all_), 300)
        used = {*zones.ONLY.values(), *(z for l in zones.LIKELY.values() for z in l), *zones.WRITTEN, *zones.SPANISH, *zones.SAME_HOUR}
        self.assertEqual(used - set(all_), set())
        self.assertEqual({*zones.ONLY, *zones.LIKELY}, set(i.KEYBOARDS))
        self.assertEqual(set(zones.COUNTRIES) - {f[0] for f in zones.table("iso3166.tab")}, set())
        for z in all_:
            zones.hour(z)
            # Each one can be found by what is shown of it, in both languages.
            for lang in i.LANGUAGES:
                self.assertIn(z, [f[0] for f in zones.find(zones.name(z, lang), lang)])

    def test_find(self):
        for text, zone in {
            "madrid": "Europe/Madrid", "  MADRID ": "Europe/Madrid", "medellin": "America/Bogota", "Medellín": "America/Bogota", "münchen": "Europe/Berlin", "londres": "Europe/London", "kolkata": "Asia/Kolkata", "delhi": "Asia/Kolkata",
            "alemania": "Europe/Berlin", "germany": "Europe/Berlin", "utc": "UTC", "Europe/Paris": "Europe/Paris", "sao paulo": "America/Sao_Paulo", "nueva york": "America/New_York", "adelaide": "Australia/Adelaide", "spain": "Europe/Madrid",
        }.items():
            self.assertEqual(self.find(text)[0][0], zone, text)
        self.assertEqual(self.find("medell"), [("America/Bogota", "Bogotá (Medellín)")])
        # In two countries: both, and nobody chooses for the person.
        self.assertEqual({z for z, _ in self.find("guadalajara")}, {"Europe/Madrid", "America/Mexico_City"})
        for nothing in ("atlantis", "", "  ", "...", "\n", "\0"):
            self.assertEqual(self.find(nothing), [], nothing)

    def test_hour(self):
        winter, summer = (zones.datetime.datetime(2026, m, 1, 12, tzinfo=zones.datetime.timezone.utc) for m in (1, 7))
        for zone, at, said in (("UTC", winter, ("12:00", "UTC")), ("Asia/Kolkata", winter, ("17:30", "UTC+5:30")), ("America/St_Johns", winter, ("08:30", "UTC-3:30")), ("Europe/Madrid", winter, ("13:00", "UTC+1")), ("Europe/Madrid", summer, ("14:00", "UTC+2")), ("Europe/London", winter, ("12:00", "UTC"))):
            self.assertEqual(zones.hour(zone, at), said)

    def test_a_plain_console(self):
        self.assertEqual(i.plain("São Paulo, Bogotá"), "Sao Paulo, Bogotá")

    def test_in_text(self):
        """Nothing is highlighted as if it were known, and a place that is not there is said."""
        def asks(*answers):
            seen, left = [], list(answers)

            def ask(kind, text, *more, first=(), **k):
                seen.append((kind, i.t(text), first[-1] if "--default-item" in first else "", list(more)))
                return True, "" if kind == "--msgbox" else left.pop(0)
            return seen, ask
        for keyboard, answers, zone, first in (("us", ["UTC"], "UTC", "other"), ("de", ["Europe/Berlin"], "Europe/Berlin", "Europe/Berlin"), ("es", ["other", "atlantis", "other", "medellin", "America/Bogota"], "America/Bogota", "other")):
            seen, ask = asks(*answers)
            with unittest.mock.patch.object(i, "ask", ask):
                self.assertEqual(i.ask_zone(keyboard), zone)
            self.assertEqual(seen[0][2], first)
            self.assertIn("UTC", seen[0][3])
        self.assertEqual([s[1] for s in seen if s[0] == "--msgbox"], ["Not found. Try a larger city nearby, or the country"])
        self.assertEqual(seen[-1][2], "America/Bogota")


class Conversation(unittest.TestCase):
    """With a program that asks, made of what it would write."""

    full = i.Drive("/dev/sdb", 100 * GB, "EXAMPLE", "FULL1234", "sata", (i.Said("a file system {kind}", kind="ext4"),), "", (i.Part(60 * GB, i.Said("a file system {kind}", kind="ext4")),))
    own = i.Drive("/dev/sdc", 100 * GB, "EXAMPLE", "USB", "usb", (), i.Said("it is in use"))
    look = ({"ask": "drives"}, {"ask": "cards"})
    go = staticmethod(lambda heard: {"ask": "install", "plan": heard[-1]["ok"]["plan"]})

    def setUp(self):
        self.keyboards, self.installed = [], []
        self.look = ({"ask": "zone", "zone": "Europe/Madrid"}, *self.look)
        now = [drive(), self.full, self.own]
        cards = [CARDS[1], i.Card("eth0", "02:00:00:00:00:01", "", True, "192.0.2.57")]
        for name, v in {"drives": lambda: list(now), "cards": lambda: cards, "use_keyboard": self.keyboards.append, "log": lambda text: None, "LANG": "en"}.items():
            self.addCleanup(setattr, i, name, getattr(i, name))
            setattr(i, name, v)

    def talk(self, *said, dies=False):
        """Each one is an object, a text as it is, or a function of what was heard until then."""
        heard = []

        def lines():
            for s in said:
                s = s(heard) if callable(s) else s
                yield s if isinstance(s, (str, bytes)) else json.dumps(s)

        def send(v):
            json.dumps(v)
            heard.append(v)
            if dies and v.get("event"):
                raise BrokenPipeError

        def works(plan, step):
            self.installed.append(plan)
            step("prepare")
            step("copy", 5, 10)
        return talk.converse(lines(), send, works), heard

    def plan(self, **change):
        return {"ask": "plan", "name": "node1", "drives": ["/dev/xS1"], "words": [""], "mac": "02:00:00:00:00:01", "address": "dhcp", "gateway": "", "dns": [], "password": "a long password", "again": "a long password"} | change

    def test_shown(self):
        """Only the program knows whether it drew. Until it says so, nobody is told that the questions are there."""
        drawn, heard = [], []
        talk.converse(iter(['{"ask": "begin"}']), heard.append, None, drawn.append)
        self.assertEqual(drawn, [])
        talk.converse(iter(['{"ask": "begin"}', '{"ask": "shown", "page": "Drive"}', '{"ask": "shown", "page": "any text"}']), heard.append, None, drawn.append)
        self.assertEqual((drawn, heard[-2], list(heard[-1])), (["Drive"], {"ok": None}, ["error"]))

    def test_keyboard_of_the_language(self):
        ask = lambda what, v: {"ask": what, what: v}
        shown = lambda *said: [v["ok"]["keyboard"] for v in self.talk(*said)[1] if "keyboard" in (v["ok"] or {})]
        self.assertEqual(shown({"ask": "begin"}, ask("language", "es"), ask("language", "en")), ["us", "es", "us"])
        self.assertEqual(self.keyboards, ["es", "us"])
        # The one that a person chose stays.
        self.assertEqual(shown(ask("language", "es"), ask("keyboard", "latam"), ask("language", "en"), ask("language", "es")), ["es", "latam", "latam"])
        self.assertEqual((set(i.USUAL), set(i.USUAL.values()) <= set(i.KEYBOARDS)), (set(i.LANGUAGES), True))
        # In text, the same one is chosen when it is asked.
        asked = []

        def ask_(kind, text, *more, first=(), **k):
            asked.append((i.t(text), list(first)))
            if len(asked) == 2:
                raise i.Stop("enough")
            return True, "es"
        with unittest.mock.patch.object(i, "ask", ask_), self.assertRaises(i.Stop):
            i.from_person()
        self.assertEqual(asked[1], ("Teclado", ["--nocancel", "--default-item", "es"]))

    def test_time_zone(self):
        def state(*said):
            z = self.talk({"ask": "begin"}, *said)[1][-1]["ok"]
            self.assertLessEqual(len(z["rows"]), zones.MOST)
            return z["zone"], z["proposed"], [r["id"] for r in z["rows"]], z
        keyboard, write, zone = (lambda k: {"ask": "keyboard", "keyboard": k}), (lambda t: {"ask": "zones", "text": t}), (lambda z: {"ask": "zone", "zone": z})
        # Nothing is known until somebody says something, and UTC is there to be chosen.
        self.assertEqual(state(keyboard("us"))[:2], ("", False))
        self.assertEqual(state(keyboard("es"))[2], ["Europe/Madrid", "Atlantic/Canary", "UTC"])
        self.assertEqual(state(keyboard("de"))[:3], ("Europe/Berlin", True, ["Europe/Berlin", "UTC"]))
        # It is proposed no more if another keyboard is chosen, and not over what somebody writes.
        self.assertEqual(state(keyboard("de"), keyboard("fr"))[:2], ("", False))
        self.assertEqual(state(write("medell"), keyboard("de"))[:3], ("", False, ["America/Bogota"]))
        # What was chosen by hand stays, and is seen, and UTC too.
        for k in i.KEYBOARDS:
            z = state(write("tokyo"), zone("Asia/Tokyo"), write(""), zone("Asia/Tokyo"), keyboard(k))
            self.assertEqual((z[:2], z[2][0], z[2][-1]), (("Asia/Tokyo", False), "Asia/Tokyo", "UTC"))
        # To write again is to look for another one.
        self.assertEqual(state(zone("Asia/Tokyo"), write("x"))[0], "")
        nothing = state(write("atlantis"))[3]
        self.assertEqual((nothing["rows"], nothing["nothing"]), ([], "Not found. Try a larger city nearby, or the country"))
        self.assertGreater(state(write("a"))[3]["more"], 0)
        self.assertIn("not known", self.talk(zone("Europe/Nowhere"))[1][-1]["error"])
        # Without one there is no plan.
        _, heard = self.talk(*self.look[1:], self.plan())
        self.assertIn("Choose a time zone", heard[-1]["error"])

    def test_whole(self):
        how, heard = self.talk({"ask": "begin"}, {"ask": "language", "language": "es"}, {"ask": "keyboard", "keyboard": "latam"}, *self.look, self.plan(), self.go, {"ask": "leave", "how": "poweroff"})
        self.assertEqual(how, "poweroff")
        self.assertEqual((len(heard[0]["ok"]["keyboards"]), heard[1]["ok"]["keyboards"][2]), (9, ("es", "Español")))
        d = heard[4]["ok"][1]
        self.assertEqual((d["parts"], d["asks_for"]), ([{"size": 60 * GB, "size_text": "60 GB", "what": "un sistema de archivos ext4", "label": ""}], "serial"))
        self.assertEqual(heard[4]["ok"][2]["refused"], "está en uso")
        # The one with a cable goes first.
        self.assertEqual([(c["cable"], c["now"]) for c in heard[5]["ok"]], [(True, "192.0.2.57"), (False, "")])
        self.assertEqual([o["id"] for o in heard[6]["ok"]["others"]], ["/dev/sdb", "/dev/sdc"])
        self.assertEqual(heard[8:11], [{"event": "step", "step": "prepare", "done": None, "of": None}, {"event": "step", "step": "copy", "done": 5, "of": 10}, {"event": "done", "address": "192.0.2.57", "may_change": True}])
        self.assertEqual((self.keyboards, len(self.installed), self.installed[0].drives[0].serial), (["es", "latam"], 1, "S1"))
        self.assertNotIn("a long password", json.dumps(heard))

    def test_only_the_last_plan_that_was_shown(self):
        first = []

        def keep(then):
            return lambda heard: first.append(heard[-1]["ok"]["plan"]) or then

        old = lambda heard: {"ask": "install", "plan": first[0]}
        for said in (
            [{"ask": "install", "plan": ""}],
            [*self.look, self.plan(), {"ask": "install", "plan": "0" * 16}],
            # Another plan, one that is wrong, or looking again, leave the one before without effect.
            [*self.look, self.plan(), keep(self.plan(name="node2")), old],
            [*self.look, self.plan(), keep(self.plan(name="BAD")), old],
            [*self.look, self.plan(), keep({"ask": "drives"}), old],
            [{"ask": "leave", "how": "reboot"}],
        ):
            first.clear()
            how, heard = self.talk(*said)
            self.assertIs(how, False)
            self.assertIn("error", heard[-1])
        self.assertEqual(self.installed, [])

    def test_all_is_checked_again(self):
        for why, change in {
            "cannot be the name": {"name": "BAD"}, "not there any more": {"drives": ["/dev/other"]}, "cannot be used: it is in use": {"drives": ["/dev/sdc"]}, "That is not it": {"drives": ["/dev/sdb"], "words": ["4321"]},
            "no network card": {"mac": "02:00:00:00:00:09"}, "lacks its prefix": {"address": "192.0.2.10"}, "is not an address": {"address": "192.0.2.10/24", "dns": ["x"]},
            "At least 10": {"password": "short", "again": "short"}, "not the same": {"again": "another password"},
            # It would change the password of somebody else.
            "cannot be written": {"password": "a long password\nroot:x", "again": "a long password\nroot:x"},
            "not understood": {"dns": [1]}, "sent something that is not understood": {"drives": []}, "that is not understood": {"drives": ["/dev/xS1", "/dev/sdb"]}, "Nothing was erased": {"drives": ["/dev/xS1", "/dev/sdb"], "words": ["", ""]},
            "cannot be a mirror": {"drives": ["/dev/xS1", "/dev/xS1"], "words": ["", ""]},
        }.items():
            _, heard = self.talk(*self.look, self.plan(**change))
            self.assertIn(why, heard[-1].get("error", heard[-1]))
        self.talk(*self.look, self.plan(drives=["/dev/sdb"], words=["1234"]), self.go)
        self.assertEqual([p.drives[0].serial for p in self.installed], ["FULL1234"])

    def test_a_mirror(self):
        _, heard = self.talk(*self.look, {"ask": "seconds", "drive": "/dev/xS1"}, {"ask": "seconds", "drive": "/dev/none"}, self.plan(drives=["/dev/xS1", "/dev/sdb"], words=["", "1234"]), self.go)
        # The one that cannot be used at all is not there.
        self.assertEqual(heard[3]["ok"], [{"id": "/dev/sdb", "why": "", "alike": True, "unused": ""}])
        self.assertIn("not there any more", heard[4]["error"])
        plan = heard[5]["ok"]
        self.assertEqual(([d["id"] for d in plan["drives"]], [d["id"] for d in plan["others"]], plan["unused"]), (["/dev/xS1", "/dev/sdb"], ["/dev/sdc"], ""))
        self.assertEqual([d.serial for d in self.installed[0].drives], ["S1", "FULL1234"])

    def test_what_is_not_understood_does_not_end_it(self):
        bad = ["", "x", "[]", "1", "null", "{}", '{"ask": "other"}', '{"ask": ["begin"]}', '{"ask": "on_begin"}', '{"ask": "begin", "more": 1}', '{"ask": "name"}', '{"ask": "name", "name": 1}', b"\xff\xfe", "[" * 60000, "x" * (talk.MOST + 1)]
        how, heard = self.talk(*bad, {"ask": "begin"})
        self.assertIs(how, False)
        self.assertEqual([h for h in heard[:-1] if "not understood" not in h.get("error", "")], [])
        self.assertIn("ok", heard[-1])

    def test_the_program_ends(self):
        # Before installing: the questions are asked in text.
        self.assertIs(self.talk(*self.look, self.plan())[0], False)
        # While it installs: what was accepted is done whole.
        how, _ = self.talk(*self.look, self.plan(), self.go, dies=True)
        self.assertEqual((how, len(self.installed)), ("reboot", 1))

    def test_it_stops(self):
        heard = []

        def fails(plan, step):
            raise i.Stop("{command} failed: {why}", command="sgdisk", why="x")

        def lines():
            yield from map(json.dumps, [*self.look, self.plan()])
            yield json.dumps(self.go(heard))
        with self.assertRaises(i.Stop):
            talk.converse(lines(), heard.append, fails)
        self.assertEqual(heard[-1], {"event": "stopped", "why": "sgdisk failed: x"})


class Port:
    """The serial port of a node: `loses` names are lost, as when the prompt is drawn again, and `refuses` passwords."""
    name = "console"

    def __init__(self, loses=0, refuses=0, silent=False):
        self.loses, self.refuses, self.silent, self.said, self.state, self.half = loses, refuses, silent, "", "off", ""
        self.passwords_seen = []

    root, run = trial.Machine.root, trial.Machine.run

    def text(self):
        return self.said

    def writes(self, text):
        pass

    def type(self, text):
        for c in text:
            if c == "\r":
                self.line, self.half = self.half, ""
                self.takes(self.line)
            elif c in "\x03\x04":
                self.half = ""
            else:
                self.half += c

    def takes(self, l):
        prompt = "\n\x1b[?7htrial1 login: "
        if self.silent:
            return
        if self.state in ("off", "login"):
            if self.state == "off" or not l:
                self.said, self.state = self.said + prompt, "login"
            elif self.loses:
                self.loses -= 1
                self.said += "\nOxhive on trial1" + prompt
            else:
                self.said, self.state = self.said + l + "\nPassword: ", "password"
        elif self.state == "password":
            self.passwords_seen.append(l)
            good, self.refuses = l == trial.PASSWORD and not self.refuses, max(self.refuses - 1, 0)
            self.said, self.state = self.said + ("\n\x1b[?2004hroot@trial1:~# " if good else "\nLogin incorrect\n" + prompt), "shell" if good else "login"
        elif l.startswith("exec sh"):
            self.said += "exec sh\n# "
        elif m := re.match(r"echo; echo @begin (\d+)", l):
            self.said += f"\n@begin {m[1]}\n\n@end {m[1]} 0\n"


class Trial(unittest.TestCase):
    def test_comes_in_by_the_console(self):
        with unittest.mock.patch.object(trial, "wait", lambda what, seconds, step=1: what()), unittest.mock.patch("time.sleep"):
            for how in ({}, {"loses": 1}, {"loses": 4}, {"refuses": 2}):
                c = Port(**how)
                self.assertTrue(c.root(5), how)
                # Never anywhere else, where it would be seen.
                self.assertEqual(set(c.passwords_seen), {trial.PASSWORD})
            # Refused each time: that is of the node. No console at all: nothing was seen of it.
            self.assertFalse(Port(refuses=9).root(5))
            with unittest.mock.patch("builtins.print"), self.assertRaises(trial.Broke):
                Port(silent=True).root(0.2)


class Thin(unittest.TestCase):
    def test_what_stays(self):
        r = thin.rules()
        k = "/usr/lib/modules/6.12.1-amd64/kernel/"
        for p in ("/usr/share/man/man8/lvm.8.gz", "/usr/share/man/es/man1/ls.1.gz", "/usr/share/locale/es/LC_MESSAGES/apt.mo", "/usr/share/doc/nano/README", "/usr/share/doc/a/examples/b", "/usr/lib/firmware/rtw89/rtw8852c_fw.bin",
                  k + "sound/pci/hda/snd-hda-intel.ko.xz", k + "drivers/media/usb/uvc/uvcvideo.ko.xz", k + "net/mac80211/mac80211.ko.xz", k + "drivers/net/wireless/ath/ath.ko.xz", k + "drivers/iio/adc/x.ko.xz"):
            self.assertTrue(thin.is_out(r, p), p)
        for p in ("/usr/share/doc/nano/copyright", "/usr/share/doc/a/b/NOTICE.txt", "/usr/share/doc/oxhive/README.md", "/usr/share/doc/oxhive-image/packages.tsv", "/usr/share/common-licenses/GPL-2", "/usr/lib/firmware/rtl_nic/rtl8168h-2.fw",
                  "/usr/lib/firmware/bnx2x/x.fw", k + "sound/core/snd.ko.xz", k + "drivers/media/cec/core/cec.ko.xz", k + "drivers/gpu/drm/i915/i915.ko.xz", k + "drivers/net/ethernet/intel/igb/igb.ko.xz", k + "drivers/infiniband/hw/mlx5/mlx5_ib.ko.xz",
                  k + "drivers/vfio/pci/vfio-pci.ko.xz", k + "drivers/iio/industrialio.ko.xz", "/usr/share/manual", "/usr/bin/man"):
            self.assertFalse(thin.is_out(r, p), p)
        # The documents of some packages are a link to those of another: with it goes the licence.
        self.assertFalse(thin.is_out(r, "/usr/share/doc/libx", folder_or_link=True))
        self.assertTrue(thin.is_out(r, "/usr/share/man/man1/x.1.gz", folder_or_link=True))

    def test_a_driver_says_what_it_needs(self):
        import lzma
        with tempfile.TemporaryDirectory() as d:
            for n, o in (("a-b.ko", open), ("a_b.ko.xz", lzma.open)):
                with o(f"{d}/{n}", "wb") as f:
                    f.write(b"\x7fELF..\0license=GPL\0depends=snd,snd-pcm\0retpoline=Y\0name=other\0vermagic=6\0")
                self.assertEqual(thin.of_module(f"{d}/{n}"), ("a_b", ["snd", "snd_pcm"]))
                with open(f"{d}/no.ko", "wb") as f:
                    f.write(b"\x7fELF")
                self.assertRaises(SystemExit, thin.of_module, f"{d}/no.ko")

    def test_what_has_grown(self):
        before = {"oxhive": 136000, "linux-image": 100000, "less": 9000}
        now = {"oxhive": 190000, "linux-image": 100200, "less": 4000, "new": 80000, "small": 2900}
        self.assertEqual(thin.grown(before, now, 3000), [("new", None, 80000), ("oxhive", 136000, 190000)])


class Repair(unittest.TestCase):
    """What the other entry of the menu decides. trial_repair.py does it with drives."""
    UUID = "01234567:89abcdef:01234567:89abcdef"

    def said(self, own="1", **more):
        return {"MD_LEVEL": "raid1", "MD_NAME": "any:oxhive", "MD_UUID": self.UUID, "MD_DEV_UUID": own} | more

    def drives(self):
        half = lambda p: {"path": p, "size": GB, "type": "part", "fstype": "linux_raid_member", "mountpoints": [None]}
        return [disk(path=f"/dev/{d}", serial=d, children=[half(f"/dev/{d}3")]) for d in ("sda", "sdb", "sdc", "sdd")]

    def test_which_drives_are_of_a_node(self):
        other = self.UUID[::-1]
        has = {"/dev/sda3": self.said("1"), "/dev/sdb3": self.said("2"), "/dev/sdc3": self.said("3", MD_UUID=other), "/dev/sdd3": self.said(MD_NAME="server:0")}
        found = repair.nodes(self.drives(), has.get)
        self.assertEqual(sorted([h.part for h in n.halves] for n in found), [["/dev/sda3", "/dev/sdb3"], ["/dev/sdc3"]])
        self.assertIn("number sda", found[0].text())
        for no in ({}, self.said(MD_LEVEL="raid5"), self.said(MD_NAME="oxhive2"), self.said(MD_UUID="; reboot")):
            self.assertFalse(repair.ours(no), no)

    def opens(self, write, choice, fails=()):
        """What is run, in its order, to open a node and close it."""
        ran, on = [], []

        def run(*a, **k):
            ran.append(" ".join(a))
            if a[1:2] == ("--assemble",):
                if len(ran) in fails:
                    raise i.Stop("it failed")
                on.append(1)
            if a[1:2] == ("--stop",):
                on.clear()
            return {"pvs": "  oxhive01ab9f\n"}.get(a[0], json.dumps(choice))
        node = repair.Node(self.UUID, ())
        with unittest.mock.patch.multiple(i, run=run, put_away=lambda g: (ran.append("away " + g), on.clear())), unittest.mock.patch.multiple(repair, running=lambda: bool(on), sysfs=lambda p, v: ran.append(f"{v} > {p}")), \
                unittest.mock.patch.object(repair.subprocess, "run"):
            with repair.opened(node, write) as o:
                self.assertEqual(o.volume("data"), "/dev/oxhive01ab9f/data")
        self.assertFalse(on, "it is closed")
        return ran

    def test_looking_opens_nothing_for_writing(self):
        both = {"with": ["sda3", "sdb3"], "old": [], "apart": [], "misses": False}
        ran = self.opens(False, both)
        put, = [x for x in ran if "--assemble" in x]
        self.assertTrue("--readonly" in put and put.endswith("/dev/sda3 /dev/sdb3"), put)
        self.assertTrue(any('read_only_volume_list=["oxhive01ab9f"]' in x for x in ran), ran)
        self.assertFalse(any("frozen" in x for x in ran))
        ran = self.opens(True, both)
        put, = [x for x in ran if "--assemble" in x]
        self.assertNotIn("--readonly", put)
        # No copy between both can begin: it waits for the first write, and before it it is told not to.
        order = [next(k for k, x in enumerate(ran) if w in x) for w in ("start_ro", "--assemble", "frozen", "vgchange")]
        self.assertEqual(order, sorted(order))
        # With the best half alone, if both do not go together.
        ran = self.opens(False, both, fails={3})
        self.assertTrue([x for x in ran if "--assemble" in x][1].endswith("/dev/md0 /dev/sda3"), ran)
        with self.assertRaises(i.Stop):
            self.opens(False, both | {"with": []})

    def test_what_a_drive_says_of_itself(self):
        ata = lambda n, good=True: json.dumps({"smart_status": {"passed": good}, "ata_smart_attributes": {"table": [{"id": 197, "raw": {"string": n}}, {"id": 5, "raw": {"string": "9"}}]}})
        self.assertIn("well", repair.health(ata("0")))
        self.assertIn("7 places", repair.health(ata("7 (min 1)")))
        self.assertIn("FAILING", repair.health(ata("0", False)))
        self.assertIn("FAILING", repair.health(json.dumps({"smart_status": {"passed": True}, "nvme_smart_health_information_log": {"critical_warning": 4}})))
        for nothing in ("", "a tool said this", "{}", '{"smart_status": null}'):
            self.assertIn("nothing", repair.health(nothing))

    def test_how_a_volume_was_left(self):
        head = "Filesystem features:      has_journal{}\nFilesystem state:         {}\n"
        for want, code, said in (("closed well", 0, head.format("", "clean")), ("not closed", 0, head.format(" needs_recovery", "clean")), ("not closed", 0, head.format("", "not clean")), ("ERRORS", 0, head.format("", "clean with errors")),
                                 ("ERRORS", 0, head.format("", "clean") + "FS Error count:           2\n"), ("CANNOT", 1, "Bad magic number")):
            self.assertIn(want, repair.closed(code, said))

    def test_what_starts_the_node(self):
        a, b, c = (f"{n}1234567:89abcdef:01234567:89abcdef" for n in "012")
        found = repair.starts(f"{a}: right\n{b}: EFI/BOOT/BOOTX64.EFI; the menu, without its entry in the firmware\n{c}: right, without its entry in the firmware\nError: the node may not start from every drive\n")
        self.assertEqual(found, {a: ("", False), b: ("EFI/BOOT/BOOTX64.EFI; the menu", True), c: ("", True)})
        self.assertEqual([w in repair.start_text(found, x) for w, x in (("can start from it", a), ("may NOT", b), ("no entry", c), ("not known", "d"))], [True] * 4)

    def test_where_a_copy_can_go(self):
        part = lambda p, kind, **more: {"path": p, "size": GB, "type": "part", "fstype": kind, "mountpoints": [None]} | more
        good = disk(path="/dev/sde", children=[part("/dev/sde1", "vfat"), part("/dev/sde2", "ntfs"), part("/dev/sde3", "LVM2_member"), part("/dev/sde4", "ext4", mountpoints=["/mnt"])])
        others = [disk(path="/dev/sda", children=[part("/dev/sda2", "vfat")]), disk(path="/dev/sdf", children=[part("/dev/sdf1", "vfat")]), disk(path="/dev/sdg", ro=True, fstype="ext4"),
                  disk(path="/dev/sdh", children=[part("/dev/sdh2", "vfat", label="OXHIVE-EFI")]), disk(path="/dev/loop0", type="loop", fstype="ext4")]
        found = repair.places([good, *others], {"/dev/sda"}, {"/dev/sdf1"})
        self.assertEqual([n["path"] for n, _ in found], ["/dev/sde1", "/dev/sde2"])

    def test_a_copy_is_read_again(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(f"{d}/vms/101")
            files = {"101/a.qcow2": b"x" * 5000 + b"\0" * (3 << 20) + b"y", "101/empty": b"", "101/holes": b"\0" * (2 << 20)}
            for n, b in files.items():
                with open(f"{d}/vms/{n}", "wb") as f:
                    f.write(b)
            os.symlink("/etc/passwd", f"{d}/vms/101/link")
            os.mkdir(f"{d}/to")
            self.assertEqual(repair.copy_all(f"{d}/vms", f"{d}/to", forget=lambda: None), (3, []))
            for n, b in files.items():
                with open(f"{d}/to/{n}", "rb") as f:
                    self.assertEqual(f.read(), b, n)
            self.assertFalse(os.path.lexists(f"{d}/to/101/link"))
            self.assertEqual(subprocess.run(["sha256sum", "-c", "--quiet", "SHA256SUMS"], cwd=f"{d}/to").returncode, 0)

            def changes():
                with open(f"{d}/two/101/a.qcow2", "r+b") as f:
                    f.write(b"z")
            os.mkdir(f"{d}/two")
            with self.assertRaises(i.Stop) as e:
                repair.copy_all(f"{d}/vms", f"{d}/two", forget=changes)
            self.assertIn("a.qcow2", str(e.exception))
            repair.fits(f"{d}/vms", "ext4", 100 << 20)
            for kind, free in (("ext4", 10), ("vfat", 4 << 20)):
                self.assertRaises(i.Stop, repair.fits, f"{d}/vms", kind, free)

    def test_every_question_fits_in_the_screen(self):
        """A text that is longer than its window loses its end without saying it."""
        self.addCleanup(setattr, i, "LANG", "en")
        with open(repair.__file__, encoding="utf8") as f:
            calls = [n for n in ast.walk(ast.parse(f.read())) if isinstance(n, ast.Call) and getattr(n.func, "id", "") == "agreed"]
        self.assertGreater(len(calls), 5)
        for c in calls:
            text = i.Said(c.args[1].args[0].value, **{k.arg: i.Several(repair.VOLUMES.values()) for k in c.args[1].keywords})
            for lang in i.LANGUAGES:
                i.LANG = lang
                whole = i.t(text) + i.t(repair.alone({"misses": True, "apart": []}))
                self.assertLessEqual(len(repair.pages(whole, 1000)[0].split("\n")), 16, whole)
        many = "\n".join(f"  - {n}" for n in range(40))
        self.assertEqual("\n".join(repair.pages(many)), many)
        self.assertEqual(repair.pages("-a\n"), [" -a"])

    def test_one_that_fails_goes_back_to_the_menu(self):
        def breaks(_):
            raise KeyError("x")
        told = []
        with unittest.mock.patch.object(repair, "tell", told.append), unittest.mock.patch.object(i, "log"), unittest.mock.patch.object(i, "show"):
            repair.act(breaks, None)
        self.assertIn("could not be done: an error of this program", told[0])


if __name__ == "__main__":
    unittest.main()
