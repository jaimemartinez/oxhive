#!/usr/bin/env python3
"""Whether what the trials ask of a node is in docs/API.md, so that a name written wrong is not found after an hour.

    packaging/trial/routes.py packaging/trial/machines.py [...]"""
import re, sys

with open("docs/API.md", encoding="utf-8") as f:
    api = [(m, re.compile(re.sub(r"\\\{.*?\\\}", "[^/]+", re.escape(p)))) for m, p in re.findall(r"^\| `(GET|POST|PUT|DELETE) (/[^`?]*)`", f.read(), re.M)]
if len(api) < 100:
    sys.exit("docs/API.md is not read as it is written now")
wrong = 0
for name in sys.argv[1:]:
    with open(name, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            for method, path in re.findall(r"\"(GET|POST|PUT|DELETE)\", f?\"(?:/api)?(/[^\"?]*)", line):
                path = re.sub(r"\{[^}]*\}", "0", path)
                if path != "/login" and not any(m == method and r.fullmatch(path) for m, r in api):
                    wrong += 1
                    print(f"{name}:{n}: {method} {path} is not in docs/API.md")
sys.exit(bool(wrong))
