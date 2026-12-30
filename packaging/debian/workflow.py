#!/usr/bin/env python3
"""Writes a workflow again with its jobs in the node with Debian 13, for a trial that somebody writes in a hurry. Needs PyYAML.

    packaging/debian/workflow.py IN.yml OUT.yml

The jobs that say `container:`, or that run on something else than Ubuntu, stay as they are. In the tree that is tried has to be packaging/debian."""
import sys

import yaml

with open(sys.argv[1], encoding="utf-8") as f:
    whole = yaml.safe_load(f)
if True in whole:  # `on` is a yes for YAML
    whole["on"] = whole.pop(True)
for job in whole["jobs"].values():
    if not str(job.get("runs-on", "")).startswith("ubuntu") or "container" in job:
        continue
    job["runs-on"] = "ubuntu-24.04"
    job["defaults"] = {"run": {"shell": "python3 packaging/debian/node.py run {0}"}}
    at = next(i for i, s in enumerate(job["steps"]) if "actions/checkout" in s.get("uses", ""))
    job["steps"].insert(at + 1, {"uses": "./packaging/debian"})
with open(sys.argv[2], "w", encoding="utf-8", newline="\n") as f:
    yaml.safe_dump(whole, f, sort_keys=False, width=100000, allow_unicode=True)
