#!/usr/bin/env python3
"""The guide (docs/guide) has no broken link, no missing or forgotten picture, and its drawings use the kit.

    packaging/guide_check.py                          the whole guide; fails if something is wrong
    packaging/guide_check.py FILE...                  only what is wrong in those files (a chapter, a drawing)
    packaging/guide_check.py --style                  puts the style and the pieces of img/kit.svg in every drawing
    packaging/guide_check.py --times                  writes in the map how long each chapter takes to read
    packaging/guide_check.py --translated NAME.md...  notes in es/NAME.md which commit of the English one it was made from
    packaging/guide_check.py --untried [FILE...]      every sentence that admits that something was not tried

Spanish chapters that are missing, or made from an older English text, and what is still to be tried, are said and
do not fail. One that says it is of the English text of today has to have its titles, pictures, links and commands."""
import hashlib, os, re, struct, subprocess, sys
import xml.etree.ElementTree as xml
from collections import Counter
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parent.parent
GUIDE = ROOT / "docs" / "guide"
KIT = GUIDE / "img" / "kit.svg"
CHAPTER = re.compile(r"^\d\d-[a-z0-9-]+\.md$")
STYLE = re.compile(r"<style>/\* kit \*/.*?</style>", re.S)
PIECE = re.compile(r'<(symbol|marker) id="([^"]+)".*?</\1>', re.S)
UI = ROOT / "crates" / "oxhive-vm" / "ui"
MADE_FROM = re.compile(r"<!-- made from ([0-9a-f]{7,40}), text ([0-9a-f]{12}) -->\n?")
JOIN = re.compile(r"^\[(Español|English)\]\([^)]*\)\n+", re.M)
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
# What a sentence says when nobody has seen it happen. It is there for a while, until its trial exists.
UNTRIED = re.compile(r"""\b(?:not|never|nobody|n't|without\ being|instead\ of\ being)\b[^.|:]{0,45}\b(?:tried|tested|watched)\b(?!\ again)
    |\bun(?:tried|tested)\b |\b(?:not|never)\ (?:been\ )?(?:run|installed|done)\ for\ this\ chapter |\bno\b[^.|]{0,40}\bfor\ this\ chapter
    |\btried\b[^|]{0,60}\b(?:was|were)\ not\b |\bdid\ not\ try\b |\bw(?:as|ere)\ not\.?$ |\bread\ (?:in|from)\ the\ (?:program|code)\b
    |\bhas\ not\ run\ yet\b |\bnobody\ has\ (?:seen\ it|looked\ whether)\b |\bNo\ (?:real\ device\ was\ tried|machine\ was\ started)\b |\bcomes\ from\ the\ program\b
    |\bby\ calculation\b |\bcalculated\b |\bNOT\ DONE\ YET\b
    |\b(?:have|has|had)\ not\ (?:been\ )?seen\b |\btaken\ from\ the\ (?:program|code)\b |\bdid\ not\ provoke\b |\bnot\ provoked\b
    |\b(?:no|nunca|nadie)\b[^.|:]{0,45}\bprob(?:ado|ada|ados|adas|ó|amos)\b |\bsin\ probar\b
    |\ble[íi]d[oa]s?\ en\ el\ (?:programa|código)\b |\bpor\ cálculo\b""", re.I | re.X)
faults, notices = [], []


def fault(path, line, text):
    faults.append((path, line, text))


def read(path):
    return path.read_text(encoding="utf-8").replace("\r\n", "\n")


def prose(text, nameless=None):
    """The text without what is code, with the same lines. In `nameless`, the blocks that do not say their language."""
    blank = lambda m: re.sub(r"[^\n]", " ", m[0])
    out, fence = [], None
    for number, line in enumerate(text.split("\n"), 1):
        m = FENCE.match(line)
        if fence:
            if m and m[1].startswith(fence) and not m[2].strip():
                fence = None
            line = ""
        elif m:
            fence = m[1]
            if not m[2].strip() and nameless is not None:
                nameless.append(number)
            line = ""
        out.append(line)
    text = re.sub(r"<!--.*?-->", blank, "\n".join(out), flags=re.S)
    return re.sub(r"(`+)(?!`).+?(?<!`)\1(?!`)", blank, text)


def anchors(path, known={}):
    """The names that GitHub gives to the titles."""
    if path not in known:
        text, found, seen = read(path), {}, {}
        for line, without in zip(text.split("\n"), prose(text).split("\n")):
            if not re.match(r"#{1,6} ", without):
                continue
            title = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", line.lstrip("#").strip())
            name = re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")
            seen[name] = seen.get(name, -1) + 1
            found[f"{name}-{seen[name]}" if seen[name] else name] = 1
        known[path] = found | dict.fromkeys(re.findall(r'<a (?:id|name)="([^"]+)"', text), 1)
    return known[path]


def there(path):
    """Whether it exists with those very capitals: Windows does not mind them, GitHub does."""
    try:
        parts = path.relative_to(ROOT).parts
    except ValueError:
        return False
    here = ROOT
    for part in parts:
        if not here.is_dir() or part not in os.listdir(here):
            return False
        here /= part
    return True


def page(path, used):
    nameless = []
    clean = prose(read(path), nameless)
    at = lambda m: clean.count("\n", 0, m.start()) + 1
    titles = len(re.findall(r"^# ", clean, re.M))
    if titles != 1:
        fault(path, 1, f"has {titles} titles with one #, and it has to be one")
    for line in nameless:
        fault(path, line, "a block of code does not say its language (sh, json, text)")
    for m in re.finditer("\u2014", clean):
        fault(path, at(m), "has a long dash")
    for m in re.finditer(r"[\U0001F300-\U0001FAFF\u2600-\u27BF\uFE0F]", clean):
        fault(path, at(m), "has an emoji")
    for m in re.finditer(r"<img\b", clean):
        fault(path, at(m), "a picture goes with ![what it tells](img/NAME)")
    for m in re.finditer(r"(!?)\[((?:[^\[\]]|\[[^\]]*\])*)\]\(<?([^)\s>]+)>?(?:\s+\"[^\"]*\")?\)", clean):
        picture, words, target = m[1], m[2], unquote(m[3])
        for inner in re.finditer(r"!\[([^\]]*)\]\(([^)\s]+)\)", words):  # a picture that is a link
            shown(path, at(m), inner[1], unquote(inner[2]), used)
        if picture:
            shown(path, at(m), words, target, used)
            continue
        if re.match(r"[a-z][a-z0-9+.-]*:", target):
            continue
        file, _, anchor = target.partition("#")
        to = Path(os.path.normpath(path.parent / file)) if file else path
        if not there(to):
            fault(path, at(m), f"links {target}, which does not exist")
        elif anchor and to.suffix == ".md" and anchor not in anchors(to):
            fault(path, at(m), f"links {target}, and that page has no such title")


def shown(path, line, words, target, used):
    if ":" in target:
        return fault(path, line, f"the picture {target} is not of the guide")
    to = Path(os.path.normpath(path.parent / target))
    if not there(to):
        return fault(path, line, f"shows {target}, which does not exist")
    used.add(to)
    if not 20 <= len(words) <= 200:
        fault(path, line, f"the text of {target} has {len(words)} letters, and it has to have 20 to 200")
    if re.match(r"(an? |una? )?(image|picture|screenshot|drawing|imagen|captura|dibujo)\b", words, re.I):
        fault(path, line, f"the text of {target} says that it is a picture, and not what it tells")


def drawing(path):
    text, size = read(path), path.stat().st_size
    if size > 60_000:
        fault(path, 1, f"weighs {size // 1000} KB, and the most is 60")
    try:
        root = xml.fromstring(text)
    except xml.ParseError as why:
        return fault(path, why.position[0], f"cannot be read: {why}")
    ns = "{http://www.w3.org/2000/svg}"
    view = (root.get("viewBox") or "").split()
    if len(view) != 4 or root.get("width") != view[2] or root.get("height") != view[3] or view[2] != "720":
        fault(path, 1, "viewBox, width and height do not say the same, or it is not 720 wide")
    for name in ("title", "desc"):
        found = root.find(ns + name)
        if found is None or not (found.text or "").strip():
            fault(path, 1, f"has no <{name}>")
    if root.get("role") != "img" or root.get("aria-labelledby") != "title desc":
        fault(path, 1, 'has no role="img" with aria-labelledby="title desc"')
    if not any("paper" in (e.get("class") or "").split() for e in root.iter(ns + "rect")):
        fault(path, 1, 'has no sheet: <rect class="paper" ...>')
    if root.find(f".//{ns}text") is None:
        fault(path, 1, "has no real <text>")
    for e in root.iter():
        name = str(e.tag).replace(ns, "")
        if name in ("script", "foreignObject", "image", "animate", "animateTransform", "a"):
            fault(path, 1, f"uses <{name}>")
        for key, value in e.attrib.items():
            if key.endswith("href") and not value.startswith("#"):
                fault(path, 1, f"takes {value} from outside")
            if key.startswith("on"):
                fault(path, 1, f"has {key}")
    for m in re.finditer(r"font(?:-size)?\s*[:=][^;}\n]*?\b(\d+(?:\.\d+)?)px|font-size=\"(\d+(?:\.\d+)?)", text):
        if float(m[1] or m[2]) < 14:
            fault(path, text.count("\n", 0, m.start()) + 1, f"has text of {m[1] or m[2]} px, and the least is 14")
    ids = {e.get("id") for e in root.iter()}
    for name in sorted({a or b for a, b in re.findall(r'href="#([^"]+)"|url\(#([^)]+)\)', text)}):
        if name not in ids:
            fault(path, 1, f"uses #{name}, which it does not have")
    if path != KIT:
        kit = read(KIT)
        pieces = {m[2]: m[0] for m in PIECE.finditer(kit)}
        if STYLE.search(kit)[0] not in text or text.count("<style") != 1:
            fault(path, 1, "its style is not that of the kit (guide_check.py --style corrects it)")
        for m in PIECE.finditer(text):
            if m[0] != pieces.get(m[2], m[0]):
                fault(path, text.count("\n", 0, m.start()) + 1, f"its piece {m[2]} is not that of the kit (guide_check.py --style corrects it)")


def photo(path):
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return fault(path, 0, "is not a PNG")
    wide = struct.unpack(">I", data[16:20])[0]
    if wide > 1280:
        fault(path, 0, f"is {wide} wide, and the most is 1280")
    if len(data) > 200_000:
        fault(path, 0, f"weighs {len(data) // 1000} KB, and the most is 200")


def text_mark(text):
    """The mark of an English text. The line that joins the languages does not count."""
    text = re.sub(r"\| \d+ min \|$", "| |", JOIN.sub("", text, count=1), flags=re.M)  # nor how long a chapter takes to read
    return hashlib.sha256(text.encode()).hexdigest()[:12]


def made_from(english):
    return text_mark(read(english))


def shape(path):
    """What a translation keeps: the titles in their order; the pictures, the links and the commands, in any."""
    clean = prose(JOIN.sub("", read(path), count=1))
    pictures, links = Counter(), Counter()
    for m in re.finditer(r"(!?)\[(?:[^\[\]]|!?\[[^\]]*\](?:\([^)]*\))?)*\]\(<?([^)\s>]+)>?(?:\s+\"[^\"]*\")?\)", clean):
        for inner in re.findall(r"!\[[^\]]*\]\(([^)\s]+)\)", m[0][1:]):
            pictures[Path(inner).name] += 1
        target = unquote(m[2])
        if m[1]:
            pictures[Path(target).name] += 1
        elif re.match(r"[a-z][a-z0-9+.-]*:", target):
            links[target] += 1
        else:
            file, _, anchor = target.partition("#")
            to = Path(os.path.normpath(path.parent / file)) if file else path
            place = list(anchors(to)).index(anchor) + 1 if anchor and there(to) and anchor in anchors(to) else 0
            if to.parent == GUIDE and path.parent != GUIDE and there(GUIDE / "es" / to.name):
                fault(path, clean.count("\n", 0, m.start()) + 1, f"links {target}, and there is a Spanish one")
            to = GUIDE / to.name if to.parent == GUIDE / "es" else to
            links[os.path.relpath(to, ROOT).replace(os.sep, "/") + (f", title {place}" if place else "")] += 1
    code = Counter(m[2] for m in re.finditer(r"^ *```(sh|json|toml|yaml|python)\n(.*?)^ *```$", read(path), re.S | re.M))
    return [len(m) for m in re.findall(r"^(#{1,6}) ", clean, re.M)], pictures, links, code


def differs(english, other):
    (titles, *mine), (theirs, *its) = shape(english), shape(other)
    found = []
    if titles != theirs:
        at = next((i for i, (a, b) in enumerate(zip(titles, theirs)) if a != b), min(len(titles), len(theirs)))
        found.append(f"its titles are not those of the English one, from number {at + 1} ({len(theirs)} and {len(titles)})")
    for what, a, b in zip(("picture", "link", "code"), mine, its):
        a, b = (Counter({name.strip().split("\n")[0]: n for name, n in c.items()}) for c in (a - b, b - a))
        found += [f"lacks the {what} {name}" for name in a.elements()]
        found += [f"has the {what} {name}, and the English one does not" for name in b.elements()]
    return found


def spanish(chapters):
    missing = []
    for english in chapters:
        other = GUIDE / "es" / english.name
        if not other.exists():
            missing.append(english.name)
            continue
        for path, link in ((english, f"[Español](es/{english.name})"), (other, f"[English](../{english.name})")):
            if link not in "\n".join(read(path).split("\n")[:6]):
                fault(path, 1, f"does not join the languages under its title: {link}")
        mark = MADE_FROM.search(read(other))
        found = differs(english, other)
        if not mark:
            fault(other, 1, "does not say from which English text it was made (guide_check.py --translated writes it)")
        elif mark[2] != made_from(english):
            notices.append("; ".join([f"es/{english.name} is of an older English text, that of {mark[1]}", *found]))
        else:
            for text in found:
                fault(other, 1, text)
    if missing:
        notices.append(f"in Spanish {len(missing)} of {len(chapters)} are missing: {', '.join(missing)}")


def menu():
    """The names of the pages in the menu and in the tabs, and those that a page has as its title and nobody finds there."""
    shown, others = set(), set()
    for line in re.findall(r"^  \{ path: .*$", read(UI / "pages.js"), re.M):
        label, tab = (re.search(rf'\b{key}: "([^"]+)"', line) for key in ("label", "tab"))
        if "hidden: true" in line:
            continue
        if "group:" in line or not tab:
            shown.add(label[1])
        else:
            others.add(label[1])
        if tab:
            shown.add(tab[1])
    for path in UI.glob("*.js"):
        others |= set(re.findall(r'"h1", \{\}, "([^"]+)"', read(path)))
    return shown, others - shown


def named(paths):
    shown, others = menu()
    if len(shown) < 20:
        fault(UI / "pages.js", 1, "the names of the pages could not be read from it")
    for path in paths:
        for m in re.finditer(r"\b(?:in|of|en|de)\s+(?:the page |la página )?\*\*([^*]+)\*\*", read(path), re.I):
            if m[1] in others:
                fault(path, read(path).count("\n", 0, m.start()) + 1, f"sends to {m[1]}, which is the title of a page and is not in the menu")
        if path == GUIDE / "03-the-page.md":
            for name in sorted(n for n in shown if n not in read(path)):
                fault(path, 1, f"does not have the page {name}, which is in the menu or is a tab")


def untried(paths):
    """(page, line, sentence) of each one. A sentence may go on in the next line."""
    found = []
    for path in paths:
        text = re.sub(r"^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$", lambda m: re.sub(r"[^\n]", " ", m[0]), read(path), flags=re.S | re.M)
        for block in re.finditer(r"(?:[^\n]+\n?)+", text):
            # A row of a table and a point of a list are apart from the next one.
            for part in re.finditer(r"(?:^(?:\||\s*(?:[-*]|\d+\.) ).*\n?|(?:^(?!\||\s*(?:[-*]|\d+\.) ).*\n?)+)", block[0], re.M):
                for s in re.finditer(r".+?(?:[.!?](?=[\s*)|])|$)", part[0].replace("\n", " "), re.S):
                    m = UNTRIED.search(s[0])
                    if m:
                        at = block.start() + part.start() + s.start() + m.start()
                        found.append((path, text.count("\n", 0, at) + 1, s[0].strip(" |<!->")))
    return found


def pages_of(folder):
    return [p for p in sorted(folder.glob("*.md")) if p.name != "STYLE.md"]


def check(only):
    pages = sorted(GUIDE.glob("*.md")) + sorted((GUIDE / "es").glob("*.md"))
    used = set()
    for path in pages:
        page(path, used)
        if not CHAPTER.match(path.name) and path.name not in ("README.md", "STYLE.md"):
            fault(path, 1, "is not called NN-name.md")
        if path.parent != GUIDE and not (GUIDE / path.name).exists():
            fault(path, 1, "has no English chapter")
    for folder in (GUIDE, GUIDE / "es"):
        chapters = [p for p in pages if p.parent == folder and CHAPTER.match(p.name)]
        index = folder / "README.md"
        if folder != GUIDE and not index.exists():
            continue  # the Spanish map comes when there is something to put in it
        links = {m.split("#")[0] for m in re.findall(r"\]\(([^)\s]+)\)", prose(read(index)))}
        for path in chapters:
            if path.name not in links:
                fault(path, 1, f"is not in the map, {index.relative_to(ROOT).as_posix()}")
    for folder in (GUIDE / "img", GUIDE / "es" / "img"):
        for path in sorted(p for p in folder.glob("**/*") if p.is_file()):
            {".svg": drawing, ".png": photo}.get(path.suffix, lambda p: fault(p, 0, "is neither SVG nor PNG"))(path)
            if path not in used:
                fault(path, 0, "is not shown in any page")
    named([p for p in pages if CHAPTER.match(p.name)])
    spanish(pages_of(GUIDE))
    waits = [f"{p.name} {n}" for p in pages if p.name != "STYLE.md" and (n := len(re.findall(r"<!-- (?:pending|To write|IMAGE)", read(p))))]
    if waits:
        notices.append("places marked for a change that is to come: " + ", ".join(waits))
    left = untried(pages_of(GUIDE))
    if left:
        names = {}
        for path, *_ in left:
            names[path.name] = names.get(path.name, 0) + 1
        notices.append(f"{len(left)} sentences say that something was not tried (--untried shows them): " + ", ".join(f"{n} {c}" for n, c in names.items()))
    mine = [f for f in faults if not only or f[0] in only]
    for path, line, text in mine:
        print(f"{path.relative_to(ROOT).as_posix()}{f':{line}' if line else ''}: {text}")
    for text in [] if only else notices:
        print("notice:", text)
    print(f"{len(pages)} pages, {len(used)} pictures, {len(mine)} faults")
    return 1 if mine else 0


def style():
    kit = read(KIT)
    whole, pieces = STYLE.search(kit)[0], {m[2]: m[0] for m in PIECE.finditer(kit)}
    for path in sorted(GUIDE.glob("**/img/*.svg")):
        before = read(path)
        after = PIECE.sub(lambda m: pieces.get(m[2], m[0]), STYLE.sub(lambda _: whole, before))
        if path != KIT and after != before:
            path.write_bytes(after.encode())
            print("corrected", path.relative_to(ROOT).as_posix())
    return 0


def times():
    """200 words a minute and 15 seconds for each picture. Neither the code nor the folded answers are counted."""
    for index in (GUIDE / "README.md", GUIDE / "es" / "README.md"):
        if not index.exists():
            continue

        def row(m):
            path = index.parent / m[2]
            if not path.exists():
                return m[0]
            text = prose(re.sub(r"<details>.*?</details>", "", read(path), flags=re.S))
            pictures = len(re.findall(r"!\[[^\]]*\]\([^)]*\)", text))
            words = len(re.findall(r"\w[\w'-]*", re.sub(r"\]\([^)]*\)", "]", re.sub(r"!\[[^\]]*\]\([^)]*\)", "", text))))
            return f"{m[1]}| {max(1, round(words / 200 + pictures / 4))} min |"

        index.write_bytes(re.sub(r"^(\| \[[^\]]*\]\((\d\d-[^)#]+\.md)\).*?)\|[^|\n]*\|$", row, read(index), flags=re.M).encode())
    return 0


def translated(names):
    for name in names:
        git = subprocess.run(["git", "log", "-1", "--format=%H", "--", f"docs/guide/{name}"], cwd=ROOT, capture_output=True, text=True)
        if git.returncode or not git.stdout.strip():
            sys.exit(f"{name}: no commit of it was found. {git.stderr.strip()}")
        old = subprocess.run(["git", "show", f"HEAD:docs/guide/{name}"], cwd=ROOT, capture_output=True)
        if old.returncode or text_mark(old.stdout.decode().replace("\r\n", "\n")) != made_from(GUIDE / name):
            sys.exit(f"{name}: the English text has changes that are not in a commit")
        path, mark = GUIDE / "es" / name, f"<!-- made from {git.stdout[:8]}, text {made_from(GUIDE / name)} -->\n"
        path.write_bytes((mark + MADE_FROM.sub("", read(path))).encode())
    return 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    args = sys.argv[1:]
    if args[:1] == ["--style"]:
        sys.exit(style())
    if args == ["--times"]:
        sys.exit(times())
    if args[:1] == ["--translated"] and args[1:]:
        sys.exit(translated(args[1:]))
    if args[:1] == ["--untried"]:
        left = untried([Path(a).resolve() for a in args[1:]] or pages_of(GUIDE))
        for path, line, sentence in left:
            print(f"{path.name}:{line}: {sentence}")
        print(len(left), "to try")
        sys.exit(0)
    if any(a.startswith("-") for a in args):
        sys.exit(__doc__)
    sys.exit(check({Path(a).resolve() for a in args}))
