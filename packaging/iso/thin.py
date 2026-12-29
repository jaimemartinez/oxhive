#!/usr/bin/env python3
"""What the image does without (left-out.cfg), and how much it weighs.

    thin.py apply ROOT               deletes what was there before dpkg had the list
    thin.py check ROOT               says what is wrong: what should not be there, and drivers or licences that ask for what is not
    thin.py verify ROOT PACKAGE...   what dpkg says of these packages, but what is left out
    thin.py weigh LIMIT IMAGE ROOT INITRD...
                                     nothing if it is under so many MB. If not, what has grown since weights.tsv"""
import fnmatch, lzma, os, re, stat, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
CFG = f"{HERE}/left-out.cfg"


def rules(path=CFG):
    out = []
    with open(path, encoding="utf-8") as f:
        for l in f:
            if not (l := l.strip()) or l[0] == "#":
                continue
            if not (m := re.fullmatch(r"path-(exclude|include)=(/[^\s\[\]?\\]+)", l)):
                raise SystemExit(f"{path}: it is not understood: {l}")
            out.append((m[1] == "exclude", m[2]))
    return out


def is_out(rules, path, folder_or_link=False):
    """As dpkg does it: the last rule counts, but a folder or a link stays if some rule could keep something in it."""
    skip = False
    for out, pattern in rules:
        if fnmatch.fnmatchcase(path, pattern):
            skip = out
    if skip and folder_or_link:
        return not any(path.startswith(p.split("*")[0].rstrip("/") + "/") for out, p in rules if not out)
    return skip


def there(root, rules):
    """The files that should not be there."""
    for top in sorted({p.split("*")[0].rsplit("/", 1)[0] for out, p in rules if out}):
        for at, folders, files in os.walk(root + top):
            for n in sorted(files + [f for f in folders if os.path.islink(os.path.join(at, f))]):
                p = os.path.join(at, n)
                if is_out(rules, p[len(root):], os.path.islink(p)):
                    yield p


def apply(root):
    r = rules()
    for p in list(there(root, r)):
        os.remove(p)
    # Of what fills these folders nothing is left. The first level stays: some packages count on it.
    for top in ("usr/share/locale", "usr/share/info", "usr/share/doc"):
        for at, _, _ in os.walk(f"{root}/{top}", topdown=False):
            if at != f"{root}/{top}" and not os.listdir(at):
                os.rmdir(at)
    for n in range(1, 9):
        os.makedirs(f"{root}/usr/share/man/man{n}", exist_ok=True)


def of_module(path):
    """Its name and the ones that it needs, which are written inside."""
    with (lzma.open if path.endswith(".xz") else open)(path, "rb") as f:
        m = re.search(rb"\0depends=([\w,-]*)\0", f.read())
    if not m:
        raise SystemExit(f"{path} does not say what it needs")
    same = lambda n: n.replace("-", "_")
    return same(os.path.basename(path).split(".ko")[0]), [same(d) for d in m[1].decode().split(",") if d]


def modules(root):
    for kernel in sorted(os.listdir(f"{root}/usr/lib/modules")):
        names, needs = set(), {}
        for at, _, files in os.walk(f"{root}/usr/lib/modules/{kernel}/kernel"):
            for n in files:
                if re.search(r"\.ko(\.xz)?$", n):
                    name, needs[os.path.join(at, n)] = of_module(os.path.join(at, n))
                    names.add(name)
        if len(names) < 1500:
            yield f"{kernel} only has {len(names)} drivers"
        lost = {}
        for p, d in needs.items():
            for x in d:
                if x not in names:
                    lost.setdefault(x, []).append(p.split("/kernel/")[1])
        for x, of in sorted(lost.items()):
            yield f"{x} is not there, and these ask for it: {' '.join(sorted(of)[:6])}{' ...' if len(of) > 6 else ''} ({len(of)})"
        # Those that a server needs, in case a line of the list takes more than it says.
        for x in ("vfio_pci", "kvm_intel", "kvm_amd", "e1000e", "igb", "ixgbe", "i40e", "ice", "tg3", "bnx2x", "r8169", "mlx5_core", "mlx5_ib", "nvme", "ahci", "megaraid_sas", "mpt3sas", "qla2xxx", "i915", "amdgpu", "ast", "mgag200", "xhci_pci", "usb_storage", "uas", "ext4", "xfs", "nfsv4", "cifs", "vhost_net", "bridge", "bonding", "dm_thin_pool", "raid1"):
            if x not in names:
                with open(f"{root}/usr/lib/modules/{kernel}/modules.builtin", encoding="utf-8") as f:
                    if not re.search(rf"/{x.replace('_', '[_-]')}\.ko", f.read()):
                        yield f"without the driver {x}"


def verify(root, *packages):
    """What dpkg says of them, but what is missing because of the list."""
    r = rules()
    for p in packages:
        said = subprocess.run(["chroot", root, "dpkg", "--verify", p], stdout=subprocess.PIPE, text=True).stdout
        for l in said.splitlines():
            if not (l.startswith("missing") and is_out(r, "/" + l.split("/", 1)[1])):
                yield f"{p}: {l}"


def notices(root):
    """What a licence says that is in a file of its package, or in another one, has to be there."""
    r, all_ = rules(), set()
    for at, _, files in os.walk(f"{root}/var/lib/dpkg/info"):
        for n in files:
            if n.endswith(".list"):
                with open(os.path.join(at, n), encoding="utf-8") as f:
                    all_.update(f.read().split("\n"))
    for d in sorted(os.listdir(f"{root}/usr/share/doc")):
        p = f"{root}/usr/share/doc/{d}/copyright"
        if os.path.isfile(p):
            with open(p, encoding="utf-8", errors="replace") as f:
                for x in sorted({x.rstrip(".,") for x in re.findall(r"/usr/share/(?:doc|common-licenses)/[\w.+/-]+", f.read())}):
                    if x in all_ and is_out(r, x) and not os.path.lexists(root + x):
                        yield f"the licence of {d} asks for {x}"


def check(root):
    out = list(there(root, rules()))
    if out:
        yield f"{len(out)} files should not be there: {' '.join(p[len(root):] for p in out[:8])}"
    with open(f"{root}/etc/dpkg/dpkg.cfg.d/oxhive", "rb") as f, open(CFG, "rb") as g:
        if f.read() != g.read():
            yield "dpkg does not have the list"
    yield from modules(root)
    yield from notices(root)


def weights(root, files):
    """In KB: every package as dpkg says, whatever its version, and the parts of the image."""
    said = subprocess.run(["chroot", root, "dpkg-query", "-W", "-f", "${Installed-Size}\t${Package}\n"], stdout=subprocess.PIPE, text=True, check=True).stdout
    out = {}
    for l in said.splitlines():
        size, name = l.split("\t")
        name = re.sub(r"^(linux-image)-\d.*", r"\1", name)
        out[name] = out.get(name, 0) + int(size or 0)
    return out | {"image: " + re.sub(r"(\.img)?-\d.*", "", os.path.basename(f)): os.path.getsize(f) // 1000 for f in files}


def grown(before, now, least):
    """Those that weigh at least so much more, the worst first. What is not in the list weighed less than `least`."""
    more = {k: v - before.get(k, 0) for k, v in now.items() if k in before or v > least}
    return [(k, before.get(k), now[k]) for k, d in sorted(more.items(), key=lambda x: -x[1]) if d >= 500]


def weigh(limit, image, root, *files):
    size = os.path.getsize(image)
    if size <= int(limit) * 1_000_000:
        return
    yield f"the image has {size / 1e6:.0f} MB, and the most is {limit}. What has grown, in MB (packages as they are installed):"
    before = {}
    with open(f"{HERE}/weights.tsv", encoding="utf-8") as f:
        for l in f:
            if l.strip() and l[0] != "#":
                kb, name = l.rstrip("\n").split("\t")
                before[name] = int(kb)
    for name, old, new in grown(before, weights(root, files), 3000)[:20]:
        yield f"  {name}: {'less than 3' if old is None else f'{old / 1000:.1f}'} -> {new / 1000:.1f}"


if __name__ == "__main__":
    what, *a = sys.argv[1:]
    if what == "apply":
        apply(*a)
    else:
        for l in {"check": check, "verify": verify, "weigh": weigh}[what](*a):
            print(l)
