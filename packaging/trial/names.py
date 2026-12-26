#!/usr/bin/env python3
"""What `pyflakes` does not see in the trials: a function that gives its own meaning to a name of Python or of its file, and then calls it as if
it were still the other one. `all = (north, south)` and, below, `all(x for x in those)` breaks after an hour of trial.

    packaging/trial/names.py FILE..."""
import ast, builtins, sys

CALLABLE = (ast.Lambda, ast.Name, ast.Attribute, ast.Call, ast.IfExp, ast.BoolOp)
bad = 0
for file in sys.argv[1:]:
    tree = ast.parse(open(file, encoding="utf-8").read())
    above = set(dir(builtins)) | {a.asname or a.name for n in tree.body if isinstance(n, (ast.Import, ast.ImportFrom)) for a in n.names} | {n.name for n in tree.body if isinstance(n, (ast.FunctionDef, ast.ClassDef))}
    for f in ast.walk(tree):
        if not isinstance(f, ast.FunctionDef):
            continue
        inside = list(ast.walk(f))
        # What cannot be called: a tuple, a list, a text, the variable of a loop, one of several that are unpacked.
        own = {t.id for n in inside if isinstance(n, ast.Assign) and not isinstance(n.value, CALLABLE) for t in n.targets if isinstance(t, ast.Name)}
        own |= {e.id for n in inside if isinstance(n, ast.Assign) and isinstance(n.value, (ast.Tuple, ast.List, ast.Call)) for t in n.targets if isinstance(t, (ast.Tuple, ast.List)) for e in ast.walk(t) if isinstance(e, ast.Name)}
        if f.args.vararg:
            own.add(f.args.vararg.arg)
        for n in inside:
            if isinstance(n, ast.Call) and isinstance(n.func, ast.Name) and n.func.id in own & above:
                bad += 1
                print(f"{file}:{n.lineno}: `{n.func.id}` is called in {f.name}, which has given that name to something else")
sys.exit(1 if bad else 0)
