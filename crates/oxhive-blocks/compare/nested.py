#!/usr/bin/env python3
"""Opens, opens again and names disks with nested options, by the tools of the system and by ours, and says every difference.

    nested.py IMG IO OUR_IMG OUR_IO [--show N]

Each case is a few commands in a folder of its own. What is compared is what each one prints and whether it fails. It ends with 1 if there is a difference."""

import argparse
import os
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

RAW = ["img create -q -f raw r 4M", "io -f raw -c 'write -q -P 1 0 1M' -c 'write -q -P 2 1M 1M' -c 'write -q -P 3 2M 1M' -c 'write -q -P 4 3M 1M' r"]
QCOW2 = ["img create -q -f qcow2 q 4M", "io -c 'write -q -P 1 0 1M' q"]
CHAIN = QCOW2 + ["img create -q -f qcow2 -b q -F qcow2 t"]
CASES = []


def case(before, *commands):
    CASES.append(before + list(commands))


# A part of a raw file.
for part in ["offset=1M", "size=1M", "offset=1M,size=1M", "offset=1M,size=4M", "offset=5M", "offset=4M", "offset=4M,size=0", "offset=3M,size=1M", "offset=100", "offset=512,size=1000", "size=0", "size=511", "offset=1M,size=512",
             "offset=7E", "size=7E", "offset=7E,size=7E", "offset=9223372036854775807", "offset=1,size=1", "size=5M", "offset=0,size=4M", "offset=0,size=4194305", "offset=1048577", "offset=1048577,size=512"]:
    dotted = f"driver=raw,{part},file.driver=file,file.filename=r"
    nested = "json:{" + ", ".join(f'"{k}": "{v}"' for k, v in (x.split("=") for x in ["driver=raw", *part.split(",")])) + ', "file": {"driver": "file", "filename": "r"}}'
    case(RAW, f"img info --image-opts {dotted}", f"img info '{nested}'", f"img map --output=json --image-opts {dotted}")
    case(RAW, f"io --image-opts -c length -c 'read -P 2 0 512' -c 'read -P 3 1M 512' -c 'read -P 1 -s 0 -l 512 0 1k' {dotted}")
    case(RAW, f"io --image-opts -c 'write -P 9 0 512' -c 'write 4M 512' -c 'write -z 512 512' -c 'discard 1k 512' -c 'write 1048064 1024' {dotted}", "io -f raw -c 'read -v 0 16' -c 'read -v 1M 16' -c 'read -v 1049088 16' r", "img info r")
    case(RAW, f"img convert -O raw --image-opts {dotted} out", "img info out", f"img resize --image-opts {dotted} 8M", f"img resize --image-opts {dotted} 512", "img info r")
    case(RAW, f"img resize --image-opts {dotted} +1M", "img info r")

# Opening again.
again = ["", "-r", "-w", "-r -w", "-c none", "-c writeback", "-c x", "-c none -c unsafe", "-o read-only=on", "-o read-only=off", "-r -o read-only=on", "-c none -o cache.direct=on", "-o cache.direct=on", "-o cache.no-flush=on",
         "-o driver=raw", "-o driver=qcow2", "-o driver=x", "-o foo=1", "-o foo", "-o file.filename=x", "-o file.locking=off", "-o node-name=x", "-o size=1M", "-o offset=0", "-o backing=", "-o backing=x", "-o backing.driver=null-co",
         "-o backing.file.filename=x", "-o", "x", "-o a=1,,b", "-o =", "-o detect-zeroes=on", "-o detect-zeroes=x", "-o discard=unmap", "-o discard=x", "-o force-share=on", "-o auto-read-only=on"]
qcow2 = [f"-o {k}={v}" for k, values in {
    "lazy-refcounts": ["on", "off", "x", ""],
    "pass-discard-request": ["on", "off", "1"], "pass-discard-snapshot": ["on", "x"], "pass-discard-other": ["on", "x"], "discard-no-unref": ["on", "off", "x"],
    "overlap-check": ["none", "constant", "cached", "all", "blubb", ""],
    "cache-size": ["1M", "0", "64k", "x", "1", "2M"], "l2-cache-size": ["1M", "0", "64k", "x", "4096", "1T", "-1"], "refcount-cache-size": ["1M", "0", "256k", "x", "1T"],
    "l2-cache-entry-size": ["4k", "512", "64k", "1k", "33k", "128k", "0", "x", "1000"],
    "cache-clean-interval": ["0", "1", "42", "x", "-1", "4294967296", "18446744073709551615"],
}.items() for v in values]
qcow2 += [f"-o overlap-check.{k}={v}" for k in ("main-header", "active-l1", "active-l2", "refcount-table", "refcount-block", "snapshot-table", "inactive-l1", "inactive-l2", "bitmap-directory", "foo") for v in ("on", "off")]
qcow2 += ["-o overlap-check.template=x", "-o overlap-check.template=all", "-o overlap-check=none,overlap-check.template=none", "-o overlap-check=none,overlap-check.template=all", "-o overlap-check=all,overlap-check.active-l1=off",
          "-o cache-size=1M,l2-cache-size=2M", "-o cache-size=1M,refcount-cache-size=2M", "-o cache-size=1M,l2-cache-size=64k,refcount-cache-size=2M", "-o cache-size=1M,l2-cache-size=1M", "-o cache-size=1M,l2-cache-size=512k,refcount-cache-size=512k",
          "-o cache-size=1M,l2-cache-size=512k", "-o cache-size=1M,refcount-cache-size=256k", "-o lazy-refcounts=on,foo=1", "-o lazy-refcounts=on -o lazy-refcounts=off", "-o data-file=x", "-o data-file.filename=x", "-o encrypt.format=luks",
          "-o encrypt.key-secret=x", "-o encrypt.foo=x"]
for how in again + qcow2:
    case(QCOW2, f"io -c 'reopen {how}' -c 'read -P 1 0 64k' -c 'write -P 5 2M 64k' -c 'read -P 5 2M 64k' q", "img check q")
for how in again:
    case(RAW, f"io -f raw -c 'reopen {how}' -c 'read -P 1 0 64k' -c 'write -P 5 2M 64k' -c 'read -P 5 2M 64k' r")
    case(QCOW2, f"io -r -c 'reopen {how}' -c 'write -P 5 2M 64k' q")
    case(CHAIN, f"io -c 'reopen {how}' -c 'read -P 1 0 64k' -c 'write -P 5 2M 64k' t", "img info t")

# The same options when it is opened.
for how in qcow2:
    options = how.removeprefix("-o ").split(" -o ")[0]
    case(QCOW2, f"io -c 'open -o {options} q' -c 'read -P 1 0 64k' -c 'write -P 5 2M 64k'", f"img info --image-opts driver=qcow2,file.driver=file,file.filename=q,{options}")
for how in ("lazy-refcounts=on", "l2-cache-size=64k"):
    case(["img create -q -f qcow2 -o compat=0.10 q 4M"], f"io -c 'open -o {how} q' -c 'write 0 64k'", f"io -c 'reopen -o {how}' -c 'write 0 64k' q", "img check q")

# Names.
for name in ['json:{"driver":"qcow2","file":{"driver":"file","filename":"q"}}', 'json:{"driver":"qcow2","file.filename":"q"}', 'json:{"file.filename":"q"}', 'json:{"driver":"qcow2","file.driver":"file","file.filename":"q","lazy-refcounts":true}',
             'json:{"driver":"raw","file":{"driver":"qcow2","file":{"driver":"file","filename":"q"}}}', 'json:{"driver":"raw","file.filename":"q"}', 'json:{"driver":"file","filename":"q"}', 'json:{"filename":"q"}', "file:q", "json:{}",
             'json:{"driver":"qcow2"}', 'json:{"driver":"x"}', 'json:{"driver":"raw","file.driver":"x"}', 'json:{"driver":1}', 'json:{"driver":"qcow2","file":"q"}', 'json:{"driver":"qcow2","file":{"driver":"raw","file":{"driver":"file","filename":"q"}}}',
             'json:{"driver":"qcow2","file":{"driver":"raw","offset":0,"file":{"driver":"file","filename":"q"}}}', 'json:{"driver":"qcow2","file":{"driver":"file","filename":"q"},"backing":null}', 'json:{"driver":"qcow2","file":{"driver":"file","filename":"q","locking":"off"}}',
             'json:{"driver":"qcow2","file":{"driver":"file","filename":"q"},"node-name":"a"}', 'json:{"driver":"qcow2","file":{"driver":"file","filename":"q","foo":1}}', 'json:{"driver":"qcow2","foo":1,"file":{"driver":"file","filename":"q"}}',
             'json:{"driver":"null-co"}', 'json:{"driver":"null-co","size":65536,"read-zeroes":true}', 'json:{"driver":"raw","file":{"driver":"null-co","size":1048576}}', 'json:{"driver":"file"}', 'json:{"driver":"file","filename":""}',
             'json:{"driver":"file","filename":"json:{}"}', 'json:{"driver":"qcow2","file.filename":"json:{\\"driver\\":\\"file\\",\\"filename\\":\\"q\\"}"}']:
    case(QCOW2, f"img info '{name}'", f"img info -f qcow2 '{name}'", f"io -c 'read -P 1 0 512' '{name}'")
    case(QCOW2, f"img create -f qcow2 -b '{name}' -F qcow2 top", "img info top", "img info --backing-chain top", "io -c 'read -P 1 0 512' top")
for options in ["driver=qcow2,file.filename=t,backing.driver=qcow2,backing.file.filename=q", "driver=qcow2,file.filename=t,backing.file.filename=q", "driver=qcow2,file.filename=t,backing.driver=raw,backing.file.filename=q",
                "driver=qcow2,file.filename=t,backing=", "driver=qcow2,file.filename=t,backing=x", "driver=qcow2,file.filename=t,backing.foo=1", "driver=qcow2,file.filename=t,backing.driver=x", "driver=qcow2,file.filename=t,backing.driver=null-co",
                "driver=qcow2,file.filename=t,backing.lazy-refcounts=on", "file.filename=t", "t", "driver=raw,file.filename=t", "driver=qcow2,file.filename=t,backing.backing.driver=null-co", "driver=qcow2,file.filename=t,backing.file.filename=nope"]:
    case(CHAIN, f"img info --image-opts {options}", f"img info --backing-chain --image-opts {options}", f"img map --image-opts {options}", f"io --image-opts -c 'read -P 1 0 512' {options}")
    case(CHAIN, f"img info --output=json --backing-chain --image-opts {options}")
# Names that cannot be made plain, and those of a format inside of another.
RULE = '"inject-error":[{"event":"read_aio","errno":5,"sector":7}]'
STATE = '"set-state":[{"event":"l2_update","new_state":2}]'
F, D = '{"driver":"file","filename":"t"}', "blkdebug"
for name in ["blkdebug::t", "blkdebug:rules:t", "blkdebug:none:t", 'json:{"driver":"qcow2","file.filename":"blkdebug::t"}', 'json:{"driver":"qcow2","file":{"driver":"blkdebug","image":%s}}' % F,
             'json:{"driver":"qcow2","file":{"driver":"blkdebug","image":%s,%s}}' % (F, RULE), 'json:{"driver":"qcow2","file":{"driver":"blkdebug","image":%s,%s}}' % (F, STATE),
             'json:{"driver":"qcow2","file":{"driver":"blkdebug","image":%s,"align":4096}}' % F, 'json:{"driver":"qcow2","file":{"driver":"blkdebug","image":%s,"config":"rules"}}' % F,
             'json:{"driver":"qcow2","file":{"driver":"blkdebug","image":%s,"config":"rules",%s}}' % (F, RULE), 'json:{"driver":"qcow2","file.driver":"blkdebug","file.image.filename":"t"}', 'json:{"driver":"blkdebug","image":%s}' % F,
             'json:{"driver":"blkdebug","image":{"driver":"qcow2","file":%s}}' % F, 'json:{"driver":"blkdebug","image":{"driver":"qcow2","file":%s},%s}' % (F, RULE), 'json:{"driver":"raw","file":{"driver":"blkdebug","image":%s}}' % F,
             'json:{"driver":"raw","file":{"driver":"blkdebug","image":%s,%s}}' % (F, RULE), 'json:{"driver":"raw","size":65536,"file":{"driver":"blkdebug","image":%s}}' % F,
             'json:{"driver":"compress","file":{"driver":"qcow2","file":%s}}' % F, 'json:{"driver":"raw","file":{"driver":"raw","file":%s}}' % F, 'json:{"driver":"raw","file":{"driver":"raw","size":65536,"file":%s}}' % F,
             'json:{"driver":"raw","file":{"driver":"qcow2","lazy-refcounts":true,"file":%s}}' % F, 'json:{"driver":"raw","file":{"driver":"qcow2","backing":null,"file":%s}}' % F,
             'json:{"driver":"raw","file":{"driver":"qcow2","backing":{"driver":"null-co"},"file":%s}}' % F, 'json:{"driver":"qcow2","backing":{"driver":"null-co"},"file":%s}' % F, 'json:{"driver":"qcow2","backing":{"driver":"qcow2","file.filename":"q"},"file":%s}' % F,
             'json:{"driver":"qcow2","backing":{"driver":"null-co","size":65536},"file":%s}' % F, 'json:{"driver":"qcow2","file":{"driver":"qcow2","file":%s}}' % F, 'json:{"driver":"raw","file":{"driver":"compress","file":{"driver":"qcow2","file":%s}}}' % F]:
    rules = CHAIN + ["io -c quit t; printf '[inject-error]\\nevent = \"read_aio\"\\nsector = \"7\"\\n' > rules"]
    case(rules, f"img info '{name}'")
    case(rules, f"img info --backing-chain '{name}'")
    case(rules, f"img info --output=json --backing-chain '{name}'")
    case(rules, f"img map '{name}'")
    case(rules, f"img create -f qcow2 -b '{name}' -F qcow2 top", "img info --backing-chain top")
    case(rules, f"io -c 'read 1M 512' -c info '{name}'")
# Several disks as one. `b` is as `a` but for one byte, `c` as `a`, and `s` is shorter.
MANY = ["img create -q -f raw a 1M", "io -f raw -c 'write -q -P 1 0 1M' a", "img convert -f raw -O raw a b", "img convert -f raw -O raw a c", "img convert -f raw -O raw a d", "io -f raw -c 'write -q -P 9 5000 1' b", "img create -q -f raw s 512k",
        "img convert -f raw -O qcow2 a q", "img convert -f raw -O qcow2 b w"]
R = "children.%d.driver=raw,children.%d.file.filename=%s"


def votes(names, more):
    return "driver=quorum," + ",".join(R % (i, i, n) for i, n in enumerate(names)) + more


for how in [votes("abc", ",vote-threshold=2"), votes("bac", ",vote-threshold=2"), votes("abc", ",vote-threshold=3"), votes("ac", ",vote-threshold=2,blkverify=on"), votes("ab", ",vote-threshold=2,blkverify=on"), votes("ab", ",vote-threshold=2"),
            votes("abc", ",vote-threshold=2,rewrite-corrupted=on"), votes("bac", ",vote-threshold=2,read-pattern=fifo"), votes("abc", ",vote-threshold=2,read-pattern=x"), votes("abc", ",vote-threshold=0"), votes("abc", ",vote-threshold=4"), votes("abc", ""),
            votes("abc", ",vote-threshold=x"), votes("abc", ",vote-threshold=2,blkverify=on"), votes("ac", ",vote-threshold=2,blkverify=on,rewrite-corrupted=on"), votes("ac", ",vote-threshold=2,x=1"), votes("as", ",vote-threshold=1"), votes("a", ",vote-threshold=1"),
            "driver=quorum,vote-threshold=1", "driver=quorum,vote-threshold=1," + R % (1, 1, "a"), "driver=quorum,vote-threshold=1,children.0=a", "driver=quorum,vote-threshold=1,children.0.file.filename=q", "driver=quorum,vote-threshold=1,children.0.file.filename=nope",
            "driver=raw,file." + votes("abc", ",vote-threshold=2").replace(",", ",file."),
            "driver=blkverify,raw.filename=a,test.driver=raw,test.file.filename=c", "driver=blkverify,raw.filename=a,test.driver=qcow2,test.file.filename=q", "driver=blkverify,raw.filename=a,test.driver=qcow2,test.file.filename=w", "driver=blkverify,raw.filename=a",
            "driver=blkverify,test.filename=a", "driver=blkverify,raw=a,test=c", "driver=raw,file.driver=blkverify,file.raw.filename=a,file.test.driver=qcow2,file.test.file.filename=q", "file.driver=blkverify,file.raw.filename=a,file.test.file.filename=q"]:
    case(MANY, f"img info --image-opts '{how}'")
    case(MANY, f"img info --output=json --image-opts '{how}'")
    case(MANY, f"img map --output=json --image-opts '{how}'")
    case(MANY, f"io --image-opts -c 'read -P 1 0 4096' -c 'read -P 1 4096 4096' -c 'read -P 1 0 1M' '{how}'", "img compare -f raw -F raw a b")
    case(MANY, f"io --image-opts -c 'write -P 5 1000 3000' -c 'write -z 64k 64k' -c 'discard 128k 64k' -c 'read -P 5 1000 3000' -c 'read -P 0 64k 64k' -c 'read -P 1 128k 64k' -c flush '{how}'", "img compare -f raw -F raw a b", "img compare -f raw -F raw a c")
for name in ["blkverify:a:c", "blkverify:a:b", "blkverify:a:q", "blkverify:a", "blkverify:", "blkverify::c", "blkverify:a:nope", "blkverify:nope:a", "blkverify:d:blkverify:a:c", "blkverify:a:blkdebug::c",
             'json:{"driver":"quorum","vote-threshold":2,"children":[{"driver":"raw","file.filename":"a"},{"driver":"raw","file.filename":"c"}]}', 'json:{"driver":"quorum","vote-threshold":1,"children":[]}',
             'json:{"driver":"blkverify","raw":{"driver":"file","filename":"a"},"test":{"driver":"raw","file":{"driver":"file","filename":"c"}}}']:
    case(MANY, f"img info '{name}'")
    case(MANY, f"img info -f raw '{name}'")
    case(MANY, f"img info --output=json -f raw '{name}'")
    case(MANY, f"io -f raw -c 'read -P 1 0 4096' -c 'read -P 1 4096 4096' -c 'write -P 3 0 512' -c 'read -P 3 0 512' '{name}'", "img compare -f raw -F raw a c")
# What is behind, said when it is opened.
for options in ["backing.driver=null-co", "backing.driver=null-co,backing.size=1M", "backing.driver=null-co,backing.file.filename=q", "backing.driver=file", "backing.driver=file,backing.filename=q", "backing.driver=raw", "backing.driver=raw,backing.size=64k",
                "backing.driver=raw,backing.file.driver=null-co", "backing.backing.driver=null-co", "backing.backing=x", "backing.backing=", "backing.backing.file.filename=q", "backing.backing.foo=1", "backing.file.driver=null-co", "backing.file.driver=file",
                "backing.file.locking=off", "backing.filename=q", "backing.filename=nope", "backing=x", "backing=", "backing.driver=x", "backing.driver=blkdebug", "backing.driver=blkdebug,backing.image.filename=q", "data-file=x", "data-file=", "data-file.filename=x",
                "data-file.driver=null-co", "data-file.driver=x", "data-file.foo=1"]:
    for of in ("t", "q", "n"):
        one = f"driver=qcow2,file.filename={of},{options}"
        n = CHAIN + ["img create -q -f qcow2 -b null-co:// -F raw n 4M"]
        case(n, f"img map --image-opts {one}")
        case(n, f"img info --image-opts {one}")
        case(n, f"img info --backing-chain --image-opts {one}")
        case(n, f"io --image-opts -c 'read 0 64k' -c 'read 2M 64k' {one}")
for made in ["-f raw 'file:' 1M", "-f qcow2 'file:' 1M", "-f raw '' 1M", "-f qcow2 '' 1M", "-f qcow2 'json:{}' 1M", "-f qcow2 'json:{\"driver\":\"file\",\"filename\":\"x\"}' 1M", "-f raw 'json:{\"driver\":\"file\",\"filename\":\"x\"}' 1M",
             "-f qcow2 'null-co://' 1M", "-f raw 'null-co://' 1M", "-f qcow2 'blkdebug::x' 1M", "-f qcow2 'nope:x' 1M", "-f qcow2 'file:x' 1M", "-f qcow2 -b 'file:' -F raw x", "-f qcow2 -b '' x 1M"]:
    case([], f"img create {made}", "img info x")
for name in ["file:", "", "nope:x", "null-co://", "null-co://x", "null-aio://", "blkdebug:", "blkdebug::", "blkdebug:x", "nbd:", "fat:", "host_device:x"]:
    case([], f"img info '{name}'")
    case([], f"img info -f raw '{name}'")
    case([], f"io -c 'read 0 512' '{name}'")
# A name that is given as an option is a path, or it is not.
for given in ["file:q", "null-co://", "null-co://x", "blkdebug::q", "nbd://nowhere.invalid/x", "nope:q", "host_device:q", "./q", "", "json:{}"]:
    for form in ["driver=qcow2,file.filename=%s", "file.filename=%s", "driver=raw,file.filename=%s", "driver=file,filename=%s", "driver=qcow2,file.driver=file,file.filename=%s", "driver=blkdebug,image.filename=%s", "driver=raw,file.driver=blkdebug,file.image.filename=%s",
                 "driver=null-co,filename=%s", "driver=raw,file.driver=null-co,file.filename=%s", "driver=qcow2,file.filename=q,backing.file.filename=%s"]:
        case(QCOW2, f"img map --image-opts '{form % given}'")
        case(QCOW2, f"img info --image-opts '{form % given}'")
    case(QCOW2, "img info 'json:{\"driver\":\"raw\",\"file\":{\"filename\":\"%s\"}}'" % given)
    for d in ("file", "raw", "qcow2", "null-co", "blkdebug", "blkdebug,image.filename=q", "blkdebug,image.driver=qcow2", "blkdebug,image.driver=raw", "blkdebug,image.driver=qcow2,image.file.filename=q", "blkdebug,image=x", "file,filename=q", "raw,file.filename=q", "raw,file.driver=file", "null-co,size=1M", "null-aio"):
        case(QCOW2, f"io -c 'open -o driver={d} {given}' -c 'read 0 512' -c info -c map")
    case(QCOW2, f"img info -f file '{given}'", f"img map -f file '{given}'")
# Where each stretch is, below something else.
for name in ['json:{"driver":"null-co"}', 'json:{"driver":"null-co","read-zeroes":true}', 'json:{"driver":"raw","file":{"driver":"null-co"}}', 'json:{"driver":"raw","file":{"driver":"null-co","read-zeroes":true}}', "null-co://", "null-aio://",
             'json:{"driver":"raw","file":{"driver":"qcow2","file.filename":"%s"}}', 'json:{"driver":"raw","offset":65536,"file":{"driver":"qcow2","file.filename":"%s"}}', 'json:{"driver":"raw","file":{"driver":"raw","offset":65536,"file.filename":"%s"}}',
             'json:{"driver":"raw","file":{"driver":"blkdebug","image.filename":"%s"}}', 'json:{"driver":"blkdebug","image":{"driver":"qcow2","file.filename":"%s"}}', 'json:{"driver":"compress","file":{"driver":"qcow2","file.filename":"%s"}}',
             'json:{"driver":"raw","file":{"driver":"compress","file":{"driver":"qcow2","file.filename":"%s"}}}', 'json:{"driver":"qcow2","file":{"driver":"raw","offset":0,"file.filename":"%s"}}']:
    for of in ("q", "t", "n"):
        for c in ("map", "map --output=json", "info", "info --output=json", "check", "measure -O qcow2", "convert -O raw x.raw", "convert -c -O qcow2 x.q"):
            one = name.replace("%s", of)
            c, end = (c.rsplit(" ", 1)[0], " out") if c.startswith("convert") else (c, "")
            case(CHAIN + ["img create -q -f qcow2 -b null-co:// -F raw n 4M", "io -c 'write -q -P 7 128k 64k' t"], f"img {c} '{one}'{end}", *(["img map --output=json out"] if end else []))
        case(CHAIN + ["img create -q -f qcow2 -b null-co:// -F raw n 4M"], f"io -c info -c map -c length -c 'alloc 0 1M' '{one}'")
for made in ["-f raw", "-f qcow2"]:
    for behind in ["backing=x", "backing=", "backing.driver=raw", "backing.foo=1", "backing.file.filename=q"]:
        case(QCOW2, f"img info --image-opts driver=raw,file.filename=q,{behind}")
        case(QCOW2, f"io --image-opts -c 'read 0 512' driver=raw,file.filename=q,{behind}")
        case(QCOW2, f"io --image-opts -c 'read 0 512' driver=file,filename=q,{behind}")
    break
for name in ["a:b", "./a:b", "file:a:b", "file:./a:b", "file:"]:
    case([], "img create -q -f raw ./a:b 1M", f"img info '{name}'", f"img create -f qcow2 '{name}' 1M")


# Different on purpose, beside what crashes the original: ours takes what there is of so large a cache, and does not open as if nothing had been said an image
# that is not encrypted when a secret is given for it.
# And where data is under `blkverify`: the original says where it is in the one that is trusted, and ours in the one that is tried.
KNOWN = ("refcount-cache-size=1T", "encrypt.key-secret=x", "encrypt.foo=x")


def run(commands, img, io):
    out = []
    with tempfile.TemporaryDirectory() as d:
        for c in commands:
            word, rest = c.split(" ", 1)
            env = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "TOOL": {"img": img, "io": io}[word]}
            try:
                p = subprocess.run(["sh", "-c", '"$TOOL" ' + rest], cwd=d, env=env, capture_output=True, stdin=subprocess.DEVNULL, timeout=60)
                out.append(clean((p.stdout + b"--\n" + p.stderr).decode(errors="replace"), d) + f"=> {p.returncode}\n")
            except subprocess.TimeoutExpired:
                out.append("it does not end\n")
    return out


def clean(t, d):
    t = t.replace(d, "DIR")
    # A number that changes each time.
    t = re.sub(r"#block\d+", "#block", t)
    # The words of its help are ours.
    t = re.sub(r"^reopen \[.*", "HELP", t, flags=re.M)
    t = re.sub(r"\b(oxhive|qemu)-(img|io)\b", r"TOOL-\2", t)
    t = re.sub(r"[\d.]+ [KMGT]?i?B?/sec and [\d.]+ ops/sec|\d+ ops; [\d:.]+ (sec|\w+)? ?\(.*\)", "SPEED", t)
    return re.sub(r'disk size: .*|"actual-size": \d+', "ROOM", t)


def main():
    p = argparse.ArgumentParser()
    for n in ("img", "io", "our_img", "our_io"):
        p.add_argument(n)
    p.add_argument("--show", type=int, default=80)
    a = p.parse_args()
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        theirs = list(pool.map(lambda c: run(c, a.img, a.io), CASES))
        ours = list(pool.map(lambda c: run(c, a.our_img, a.our_io), CASES))
    said, bad, known = set(), 0, 0
    for commands, x, y in zip(CASES, theirs, ours):
        for c, t, o in zip(commands, x, y):
            if t != o:
                if any(k in c for k in KNOWN) or "Assertion" in t or ("img map" in c and "blkverify" in c):
                    known += 1
                    break
                bad += 1
                if c not in said and len(said) < a.show:
                    said.add(c)
                    print(f"DIFFERENT {c}\n   original {t!r}\n   ours     {o!r}")
                # What comes after it starts from another place.
                break
    print(len(CASES), "cases,", bad, "differences and", known, "that are wanted")
    sys.exit(bad > 0)


if __name__ == "__main__":
    main()
