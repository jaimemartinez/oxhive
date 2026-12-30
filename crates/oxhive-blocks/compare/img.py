#!/usr/bin/env python3
# Own. Gives the same orders to two tools of images, by turns, and compares what they say, how they end and what they leave.
#   img.py THEIRS OURS [--rounds N] [--seed N]
# THEIRS and OURS are whole paths. Exit: 0 if all is the same.
import argparse, os, random, re, shutil, subprocess, sys, tempfile, time

# Said in another way by the release of Debian 13 (10.0.13 with its own reading of the arguments) and by 10.0.16, which is the one that ours follows.
USAGE = re.compile(rb"Try '|unrecognized option|missing argument for|requires an argument|--output |invalid option --|Invalid .* specified|^kilobytes|: kilobytes|number of coroutines")
# The room on the drive depends on when the system wrote it.
ROOM = [(re.compile(rb'\d{4}-\d\d-\d\d \d\d:\d\d:\d\d|("(date-n?sec|vm-clock-n?sec)": )\d+'), rb'\1W'), (re.compile(rb'(disk size: ).*'), rb'\1X'), (re.compile(rb'("actual-size": )\d+'), rb'\1X')]


# What may be asked for behind an image, and some that no longer exist or never did.
DRIVERS = 'blkdebug blklogwrites blkreplay blkverify bochs cloop compress copy-before-write copy-on-read dmg file snapshot-access ftp ftps gluster host_cdrom host_device http https iscsi luks nbd nfs null-aio null-co nvme parallels preallocate qcow qcow2 qed quorum raw rbd replication ssh throttle vdi vhdx vmdk vpc vvfat io_uring nvme-io_uring virtio-blk-vfio-pci virtio-blk-vhost-user virtio-blk-vhost-vdpa sheepdog vxhs quorums'.split() + ['']
KINDS = [('cluster_size=%s%s' % (c, m), s) for c in ('512', '4k', '64k', '2M') for m in ('', ',extended_l2=on' if c in ('64k', '2M') else ',compat=0.10') for s in ('1M', '1G', '8G')]


def orders(rnd, rounds):
    """Lists of orders. Each list begins with a new folder that has the images of `prepare`."""
    q = lambda *a: list(a)
    yield 'create', [q('create', '-f', f, *o, 'x', *s) for f in ('raw', 'qcow2') for s in ((), ('1M',), ('1',), ('0',), ('3T',), ('1.5M',), ('1Z',), ('9E',), ('-5',)) for o in ((),)]
    options = ['cluster_size=512', 'cluster_size=2M', 'cluster_size=3k', 'cluster_size=4M', 'cluster_size=0', 'compat=0.10', 'compat=1.1', 'compat=v2', 'compat=v3', 'compat=2',
               'refcount_bits=1', 'refcount_bits=64', 'refcount_bits=128', 'refcount_bits=0', 'refcount_bits=x', 'compat=0.10,refcount_bits=8', 'lazy_refcounts=on',
               'compat=0.10,lazy_refcounts=on', 'extended_l2=on', 'extended_l2=on,cluster_size=8k', 'extended_l2=on,compat=0.10', 'extended_l2=on,cluster_size=128k',
               'preallocation=off', 'preallocation=metadata', 'preallocation=falloc', 'preallocation=full', 'preallocation=x', 'compression_type=zstd', 'compression_type=zlib',
               'compression_type=x', 'compression_type=zstd,compat=0.10', 'backing_file=a.qcow2', 'backing_file=a.qcow2,backing_fmt=qcow2', 'backing_fmt=raw', 'backing_file=',
               'data_file=d.raw', 'data_file=d.raw,data_file_raw=on', 'data_file_raw=on', 'data_file=d.raw,compat=0.10', 'data_file=d.raw,cluster_size=4k', 'size=1M', 'size=2M,size=3M',
               'foo=1', 'foo', 'nolazy_refcounts', 'lazy_refcounts', 'help', '?', 'cluster_size=64k,help', '', ',', 'compat=1.1,', 'compat=1.1,,', 'cluster_size=4k,cluster_size=8k']
    yield 'create-options', [q('create', '-f', f, '-o', o, 'x', '1M') for f in ('qcow2', 'raw') for o in options]
    yield 'create-huge', [q('create', '-f', 'qcow2', '-o', 'cluster_size=' + c, 'x', s) for c in ('512', '4k', '64k', '2M') for s in ('128G', '1T', '64T', '2P', '1E')]
    yield 'create-behind', [q('create', '-f', 'qcow2', *o) for o in (
        ('-b', 'a.qcow2', 'x'), ('-b', 'a.qcow2', '-F', 'qcow2', 'x'), ('-b', 'a.qcow2', '-F', 'raw', 'x'), ('-b', 'none', '-F', 'raw', 'x'), ('-b', 'none', '-F', 'raw', 'x', '1M'),
        ('-u', '-b', 'none', '-F', 'raw', 'x', '1M'), ('-u', '-b', 'none', '-F', 'raw', 'x'), ('-u', '-b', 'none', 'x', '1M'), ('-b', 'x', '-F', 'qcow2', 'x'), ('-b', '', 'x', '1M'),
        ('-b', 'a.raw', 'x'), ('-b', 'a.qcow2', '-F', 'foo', 'x'), ('-F', 'qcow2', 'x', '1M'), ('-b', 'a.qcow2', '-F', 'qcow2', 'x', '64M'), ('-b', 'bad.qcow2', '-F', 'qcow2', 'x'),
        ('-q', 'x', '1M'), ('x', '1M', 'more'), ('/no/x', '1M'), ('.', '1M'), ('foo:x', '1M'), ('file:x', '1M'), ('./a:x', '1M'))]
    names = ['a.raw', 'a.qcow2', 'top.qcow2', 'small.qcow2', 'packed.qcow2', 'odd.raw', 'empty.raw', 'zero.qcow2', 'v2.qcow2', 'ext.qcow2', 'pre.qcow2', 'data.qcow2', 'lost.qcow2',
             'snap.qcow2', 'bad.qcow2', 'none', '.', 'bits.qcow2', 'zstd.qcow2', 'random.bin', 'cut.qcow2']
    info = [q('info', *o, n) for n in names for o in ((), ('--output=json',), ('--backing-chain',), ('--backing-chain', '--output=json'), ('-f', 'raw'), ('-f', 'qcow2'), ('-U',))]
    yield 'info', info + [q('info'), q('info', 'a.raw', 'a.raw'), q('info', '--output=x', 'a.raw'), q('info', '-f', 'foo', 'a.raw'), q('info', '--out', 'json', 'a.raw'), q('foo')]
    maps = [q('map', *o, n) for n in names for o in ((), ('--output=json',), ('-f', 'raw', '--output=json'), ('--start-offset=70000', '--output=json'),
                                                    ('--max-length=100000', '--output=json'), ('-s', '64k', '-l', '1M'), ('-s', '1T'))]
    yield 'map', maps
    pairs = [(a, b) for a in names for b in names]
    yield 'compare', [q('compare', *o, a, b) for a, b in rnd.sample(pairs, 120) for o in ((), ('-s',), ('-p',))] + [
        q('compare', 'a.raw', 'a.raw'), q('compare', '-q', 'a.raw', 'a.qcow2'), q('compare', '-f', 'raw', '-F', 'qcow2', 'a.raw', 'a.qcow2'), q('compare', '-f', 'qcow2', 'a.raw', 'a.qcow2'),
        q('compare', 'a.raw'), q('compare', '-T', 'none', 'a.raw', 'a.qcow2'), q('compare', '-T', 'x', 'a.raw', 'a.qcow2')]
    convert = [q('convert', *o, n, 'out') for n in names for o in (
        (), ('-O', 'qcow2'), ('-O', 'qcow2', '-c'), ('-O', 'raw', '-S', '0'), ('-O', 'qcow2', '-S', '0'), ('-O', 'qcow2', '-S', '64k'), ('-p', '-O', 'qcow2'), ('-O', 'qcow2', '-o', 'cluster_size=4k'),
        ('-O', 'qcow2', '-o', 'compat=0.10'), ('-O', 'qcow2', '-o', 'preallocation=metadata'), ('-O', 'qcow2', '-o', 'extended_l2=on'), ('-O', 'qcow2', '-o', 'data_file=out.data'))]
    yield 'convert', convert
    yield 'convert-more', [q('convert', *o) for o in (
        ('a.raw', 'a.qcow2', 'out'), ('-O', 'qcow2', 'odd.raw', 'a.qcow2', 'out'), ('-c', '-O', 'qcow2', 'odd.raw', 'a.qcow2', 'out'), ('-B', 'a.qcow2', '-F', 'qcow2', '-O', 'qcow2', 'top.qcow2', 'out'),
        ('-B', 'a.qcow2', '-O', 'qcow2', 'top.qcow2', 'out'), ('-o', 'backing_file=a.qcow2', '-O', 'qcow2', 'top.qcow2', 'out'), ('-o', 'backing_file=a.qcow2,backing_fmt=qcow2', '-O', 'qcow2', 'top.qcow2', 'out'),
        ('-B', 'small.qcow2', '-F', 'qcow2', '-O', 'qcow2', 'top.qcow2', 'out'), ('-B', 'a.qcow2', '-F', 'qcow2', 'top.qcow2', 'out'), ('-n', 'a.raw', 'none.raw'), ('-n', 'a.raw', 'small.qcow2'),
        ('-n', '-O', 'qcow2', 'small.qcow2', 'a.qcow2'), ('-n', '-O', 'raw', 'a.qcow2', 'a.raw'), ('-n', '--target-is-zero', '-O', 'qcow2', 'a.raw', 'zero.qcow2'), ('--target-is-zero', 'a.raw', 'out'),
        ('-l', 's1', '-O', 'qcow2', 'snap.qcow2', 'out'), ('-l', '1', 'snap.qcow2', 'out'), ('-l', 'x', 'snap.qcow2', 'out'), ('-l', 'snapshot.name=s1', 'snap.qcow2', 'out'), ('-l', 'snapshot.id=9', 'snap.qcow2', 'out'),
        ('-l', 's1', 'a.raw', 'out'), ('-l', 's1', 'snap.qcow2', 'a.raw', 'out'), ('-c', 'a.raw', 'out'), ('-c', '-O', 'qcow2', '-o', 'preallocation=full', 'a.raw', 'out'), ('-O', 'foo', 'a.raw', 'out'),
        ('-O', 'qcow2', '-o', 'help', 'a.raw', 'out'), ('-O', 'qcow2', '-o', 'help'), ('a.raw',), (), ('-m', '0', 'a.raw', 'out'), ('-m', '1', 'a.raw', 'out'), ('-m', '16', '-W', 'a.raw', 'out'),
        ('-S', '1', 'a.raw', 'out'), ('-S', '32M', 'a.raw', 'out'), ('-t', 'none', '-T', 'none', 'a.raw', 'out'), ('-t', 'writethrough', '-O', 'qcow2', 'a.raw', 'out'), ('-t', 'x', 'a.raw', 'out'),
        ('-T', 'x', 'a.raw', 'out'), ('-C', 'a.raw', 'out'), ('-C', '-c', 'a.raw', 'out'), ('-C', '-S', '4k', 'a.raw', 'out'), ('--salvage', 'a.raw', 'out'), ('--salvage', '-C', 'a.raw', 'out'),
        ('-r', '1G', 'a.raw', 'out'), ('-r', 'x', 'a.raw', 'out'), ('--skip-broken-bitmaps', 'a.raw', 'out'), ('--bitmaps', 'a.raw', 'out'), ('a.raw', '/no/x'), ('a.raw', 'foo:x'), ('-n', '-o', 'size=1', 'a.raw', 'out'),
        ('-O', 'qcow2', '-o', 'size=1M', 'a.raw', 'out'), ('-O', 'qcow2', '-o', 'foo=1', 'a.raw', 'out'), ('-O', 'qcow2', '-o', 'cluster_size=3k', 'a.raw', 'out'))]
    yield 'more check', [q('check', *o, n) for n in names for o in ((), ('--output=json',), ('-q',), ('-f', 'qcow2'), ('-r', 'leaks'), ('-r', 'all'))] + [q('check', '-r', 'x', 'a.qcow2'), q('check'), q('check', '-T', 'x', 'a.qcow2')]
    yield 'more measure', [q('measure', '-O', f, *o, n) for n in names for f in ('raw', 'qcow2') for o in ((), ('--output=json',), ('-o', 'cluster_size=4k') if f == 'qcow2' else ('-U',))] + [
        q('measure', '-O', 'qcow2', *(('-o', o) if o else ()), '--size', s) for o in ('', 'cluster_size=512', 'cluster_size=2M', 'extended_l2=on', 'refcount_bits=1', 'refcount_bits=64', 'compat=0.10', 'compat=v3', 'compat=0.10,refcount_bits=1',
        'preallocation=full', 'preallocation=metadata', 'preallocation=x', 'backing_file=a.raw', 'cluster_size=3k', 'extended_l2=on,cluster_size=4k', 'foo=1', ',') for s in ('0', '1', '1G', '3T', '2P', '7E')] + [
        q('measure', *o) for o in ((), ('--size', '1G'), ('--size', '1', 'a.raw'), ('-f', 'raw'), ('a.raw', 'a.raw'), ('--output=x', '--size', '1'), ('-O', 'foo', '--size', '1'), ('--size', 'x'), ('--size', '-1'), ('-l', 's1', 'snap.qcow2'), ('-l', 'x', 'snap.qcow2'))]
    yield 'more measure of kinds', [q('create', '-q', '-f', 'qcow2', '-o', o, 'k%d' % i, s) for i, (o, s) in enumerate(KINDS)] + [q('snapshot', '-c', 's', 'k%d' % i) for i in range(0, len(KINDS), 2)] + [
        q('measure', '-O', 'qcow2', *(('-o', o) if o else ()), *x, 'k%d' % i) for i in range(len(KINDS)) for o in ('', 'cluster_size=512', 'cluster_size=2M', 'extended_l2=on', 'refcount_bits=64', 'compat=0.10') for x in ((), ('--output=json',))]
    yield 'more measure of secrets', [q('measure', *k, '-O', 'qcow2', '-o', 'encrypt.format=' + o, *f) for k in ((), ('--object', 'secret,id=s,data=x')) for o in (
        'luks', 'luks,encrypt.key-secret=s', 'luks,encrypt.key-secret=none', 'aes', 'foo', 'luks,encrypt.key-secret=s,cluster_size=4k', 'luks,encrypt.key-secret=s,cluster_size=2M', 'luks,encrypt.key-secret=s,encrypt.cipher-alg=aes-128',
        'luks,encrypt.key-secret=s,encrypt.cipher-alg=aes-192,encrypt.cipher-mode=cbc', 'luks,encrypt.key-secret=s,encrypt.cipher-alg=x', 'luks,encrypt.key-secret=s,encrypt.cipher-mode=x', 'luks,encrypt.iter-time=0') for f in (('--size', '1G'), ('a.qcow2',))]
    yield 'more behind', [q('create', '-f', 'qcow2', '-u', '-b', 'y', '-F', f, 'x%d' % i, '1M') for i, f in enumerate(DRIVERS)]
    yield 'more resize', [q('resize', *o, n, s) for n in ('a.raw', 'a.qcow2', 'top.qcow2', 'v2.qcow2', 'ext.qcow2', 'snap.qcow2', 'odd.raw', 'data.qcow2', 'bits.qcow2') for o, s in (
        ((), '20M'), ((), '+1M'), ((), '-1M'), (('--shrink',), '-1M'), (('--shrink',), '1M'), ((), '+0'), ((), '0'), ((), '-1T'), ((), 'x'), ((), '1000001'), (('-q',), '+64k'), (('--preallocation=falloc',), '+1M'),
        (('--preallocation=full',), '+1M'), (('--preallocation=metadata',), '+1M'), (('--preallocation=x',), '+1M'), (('--preallocation=full', '--shrink'), '-1M'))] + [q('resize'), q('resize', 'a.raw')]
    yield 'more dd', [q('dd', *o) for o in (('if=a.raw', 'of=out'), ('-O', 'qcow2', 'if=a.raw', 'of=out'), ('bs=1M', 'if=top.qcow2', 'of=out'), ('bs=4k', 'count=3', 'if=a.qcow2', 'of=out'), ('bs=4k', 'skip=5', 'if=a.raw', 'of=out'),
        ('bs=1M', 'skip=2', 'count=3', 'if=a.raw', 'of=out'), ('bs=1M', 'skip=200', 'if=a.raw', 'of=out'), ('bs=64k', 'count=1000', 'if=odd.raw', 'of=out'), ('count=0', 'if=a.raw', 'of=out'), ('bs=0', 'if=a.raw', 'of=out'), ('bs=x', 'if=a.raw', 'of=out'),
        ('if=a.raw',), ('of=out',), ('foo=1',), ('foo',), ('if=none', 'of=out'), ('-O', 'foo', 'if=a.raw', 'of=out'))]
    yield 'more snapshot', [q('snapshot', *o) for o in (('-l', 'snap.qcow2'), ('snap.qcow2',), ('-l', 'a.raw'), ('-l', 'a.qcow2'), ('-a', 's1', 'snap.qcow2'), ('-a', '2', 'snap.qcow2'), ('-a', 'x', 'snap.qcow2'), ('-d', 's1', 'snap.qcow2'), ('-d', 's1', 'snap.qcow2'),
        ('-d', 'two', 'snap.qcow2'), ('-l', '-l', 'snap.qcow2'), ('-a', 's1', 'a.raw'), ('-c', 'n', 'a.raw'), ('-c', 'n', 'v2.qcow2'), ('-c', 'n', 'ext.qcow2'), ('-c', 'n', 'data.qcow2'), ('-d', 'n', 'v2.qcow2'), ('-a', 'n', 'ext.qcow2'))]
    yield 'more bitmap', [q('bitmap', *o) for o in (('--add', 'a.qcow2', 'n'), ('--add', 'a.qcow2', 'n'), ('--add', '-g', '64k', 'a.qcow2', 'm'), ('--add', '-g', '3k', 'a.qcow2', 'o'), ('--add', '-g', '256', 'a.qcow2', 'o'), ('--disable', 'a.qcow2', 'n'), ('--enable', 'a.qcow2', 'n'),
        ('--clear', 'a.qcow2', 'n'), ('--merge', 'm', 'a.qcow2', 'n'), ('--merge', 'x', 'a.qcow2', 'n'), ('--remove', 'a.qcow2', 'm'), ('--remove', 'a.qcow2', 'm'), ('--add', 'v2.qcow2', 'n'), ('--add', 'a.raw', 'n'), ('a.qcow2', 'n'), ('-g', '64k', '--clear', 'a.qcow2', 'n'),
        ('-F', 'qcow2', '--clear', 'a.qcow2', 'n'), ('-b', 'bits.qcow2', '--clear', 'a.qcow2', 'n'), ('-b', 'bits.qcow2', '-F', 'qcow2', '--merge', 'b0', 'a.qcow2', 'n'), ('--add', '--disable', '--merge', 'b0', 'bits.qcow2', 'b2'), ('--add', 'a.qcow2'), ('--add', 'a.qcow2', 'n' * 1024))] + [
        q('info', '--output=json', 'a.qcow2'), q('info', 'bits.qcow2'), q('convert', '--bitmaps', '-O', 'qcow2', 'bits.qcow2', 'out')]
    yield 'more amend', [q('amend', *f, '-o', o, n) for n in ('a.qcow2', 'v2.qcow2', 'ext.qcow2', 'snap.qcow2', 'top.qcow2', 'data.qcow2', 'a.raw') for f, o in (
        ((), 'compat=0.10'), ((), 'compat=1.1'), (('-p',), 'compat=v3'), ((), 'compat=9'), ((), 'lazy_refcounts=on'), ((), 'lazy_refcounts=off'), ((), 'refcount_bits=1'), ((), 'refcount_bits=64'), ((), 'refcount_bits=5'), ((), 'refcount_bits=16'),
        ((), 'size=16M'), ((), 'size=1M'), ((), 'cluster_size=4k'), ((), 'foo=1'), ((), 'backing_file=x'), ((), 'data_file=x'), ((), 'data_file_raw=on'), ((), 'help'), ((), ','))] + [q('amend', 'a.qcow2'), q('amend', '-f', 'qcow2', '-o', 'help'), q('amend', '-f', 'raw', '-o', 'help'), q('amend', '-o', 'compat=1.1')]
    yield 'more rebase', [q('rebase', *o) for o in (('-F', 'raw', '-b', 'a.raw', 'top.qcow2'), ('-p', '-F', 'qcow2', '-b', 'a.qcow2', 'top.qcow2'), ('-F', 'qcow2', '-b', 'small.qcow2', 'top.qcow2'), ('-b', '', 'top.qcow2'), ('-b', 'a.qcow2', 'top.qcow2'), ('-u', '-b', 'gone', '-F', 'raw', 'top.qcow2'),
        ('-u', '-b', 'a.qcow2', '-F', 'qcow2', 'top.qcow2'), ('-b', 'none', '-F', 'raw', 'top.qcow2'), ('-b', 'a.qcow2', '-F', 'foo', 'top.qcow2'), ('top.qcow2',), ('-b', 'a.raw', '-F', 'raw', 'small.raw'), ('-b', 'a.raw', '-F', 'raw', 'empty.raw'), ('-c', '-b', 'a.raw', '-F', 'raw', 'top.qcow2'),
        ('-b', 'a.qcow2', '-F', 'qcow2', 'ext.qcow2'), ('-b', 'ext.qcow2', '-F', 'qcow2', 'v2.qcow2'), ('-b', '', 'v2.qcow2'), ('-u', 'lost.qcow2'), ('-b', 'a' * 1100, '-F', 'raw', '-u', 'top.qcow2'))]
    # Drives that fail on purpose.
    bad = lambda name, fmt, *errors: 'driver=%s,file.driver=blkdebug,file.image.driver=file,file.image.filename=%s,%s' % (fmt, name, ','.join('file.inject-error.%d.%s=%s' % (i, k, v) for i, e in enumerate(errors) for k, v in e.items()))
    read = lambda at, **more: {'event': 'none', 'iotype': 'read', 'errno': 5, 'sector': at, **more}
    yield 'more faults', [q('convert', '--image-opts', *o, bad('a.raw', 'raw', *e), 'out') for e in ([read(100)], [read(5000), read(9000)], [{'event': 'none', 'iotype': 'block-status', 'errno': 5, 'sector': 300}]) for o in (
        (), ('--salvage',), ('--salvage', '-q'), ('--salvage', '-O', 'qcow2'), ('--salvage', '-m', '1', '-S', '0'))] + [
        q('convert', '-n', '--target-image-opts', *o, 'a.raw', bad('zero.qcow2', 'qcow2', *e)) for e in ([{'event': 'flush_to_disk', 'errno': 5}], [{'event': 'none', 'iotype': 'flush', 'errno': 28}], [{'event': 'none', 'iotype': 'write', 'errno': 28, 'sector': 3000}]) for o in (
        (), ('-t', 'writeback'), ('-t', 'none'), ('-m', '1'), ('-c',))] + [q('convert', '-n', '--target-image-opts', 'a.raw', bad('pre.qcow2', 'raw', {'event': 'none', 'iotype': 'write', 'errno': 28, 'sector': 300}))] + [
        q('compare', '--image-opts', 'driver=raw,file.filename=a.raw', bad('a.raw', 'raw', read(100))), q('map', '--image-opts', bad('a.qcow2', 'qcow2', read(0))), q('commit', '--image-opts', bad('small.qcow2', 'qcow2', read(0)))]
    yield 'more formats', [q(*o) for f in ('bochs', 'cloop', 'dmg', 'foo', 'file') for o in (('create', '-f', f, 'x', '1M'), ('create', '-f', f, '-o', 'help'), ('create', '-f', 'qcow2', '-u', '-b', 'y', '-F', f, 'x', '1M'), ('convert', '-O', f, 'a.raw', 'out'),
        ('convert', '-O', f, '-o', 'help'), ('dd', '-O', f, 'if=a.raw', 'of=out'), ('measure', '-O', f, '--size', '1'), ('amend', '-f', f, '-o', 'help'), ('info', '-f', f, 'a.raw')) if f != 'file' or o[0] in ('info', 'amend')] + [
        q('create', '-f', 'qcow2', 'x', '3P'), q('create', '-f', 'qcow2', '-o', 'cluster_size=64k', 'x', '3P'), q('create', '-f', 'qcow2', '-o', 'cluster_size=512', 'x', '3T')]
    yield 'more formats of a file', [q(*o) for f in ('bochs', 'cloop', 'dmg') for n in ('a.raw', 'a.qcow2', 'none') for i, o in enumerate( (('create', '-f', f, n, '1M'), ('create', '-f', f, '-o', 'help', n), ('create', '-f', f, '-o', 'foo=1', n, '1M'),
        ('amend', '-f', f, '-o', 'help', n), ('amend', '-f', f, '-o', 'foo=1', n), ('convert', '-O', f, 'a.raw', n), ('convert', '-O', f, '-o', 'help', 'a.raw', n), ('convert', '-n', '-O', f, 'a.raw', n), ('convert', '-f', f, n, 'out'),
        ('dd', '-O', f, 'if=a.raw', 'of=' + n), ('dd', '-f', f, 'if=' + n, 'of=out'), ('info', '-f', f, n), ('check', '-f', f, n), ('check', '-r', 'all', '-f', f, n), ('map', '-f', f, n), ('compare', '-f', f, '-F', 'raw', n, 'a.raw'), ('resize', '-f', f, n, '2M'),
        ('commit', '-f', f, n), ('rebase', '-u', '-f', f, '-b', '', n), ('snapshot', '-l', n), ('bench', '-f', f, '-c', '1', n), ('bench', '-w', '-f', f, '-c', '1', n), ('bitmap', '--add', '-f', f, n, 'b'), ('measure', '-f', f, n)))
        # The two others cannot be opened yet, so only what does not read them.
        if f == 'bochs' or n == 'none' or i < 8]
    yield 'more snapshots to read', [q(*o, '-l', which, *n) for which in ('snapshot.foo=1', 'snapshot.=1', 'snapshot.name', 'snapshot.name=', 'snapshot.id=1,foo=2', 'snapshot.id=1,snapshot.name=s1', 'snapshot.id=1,snapshot.name=x', 'snapshot.id=1,,2', 'snapshot.name=s1,id=x',
        'snapshot.name=s1,', 'snapshot.', 'snapshot.name=two') for o, n in ((('convert',), ('snap.qcow2', 'out')), (('convert',), ('a.raw', 'out')), (('convert',), ('none', 'out')), (('convert', '-t', 'x'), ('snap.qcow2', 'out')), (('convert',), ()),
        (('measure',), ('snap.qcow2',)), (('measure',), ('none',)), (('measure', '--size', '1'), ()), (('measure', '-O', 'foo'), ('snap.qcow2',)))]
    yield 'more commit', [q('commit', *o) for o in (('a.raw',), ('a.qcow2',), ('lost.qcow2',), ('-b', 'x', 'top.qcow2'), ('-d', 'top.qcow2'), ('top.qcow2',), ('-q', 'top.qcow2'), ('-p', 'top.qcow2'), ('-t', 'x', 'top.qcow2'), ('-r', 'x', 'top.qcow2'))] + [
        q('create', '-q', '-f', 'qcow2', '-b', 'top.qcow2', '-F', 'qcow2', 'third.qcow2'), q('commit', '-b', 'a.qcow2', 'third.qcow2'), q('commit', '-b', 'top.qcow2', 'third.qcow2'), q('commit', 'third.qcow2')]
    pick = lambda *a: rnd.choice(a)
    for r in range(rounds):
        some = []
        for _ in range(12):
            what = pick('create', 'convert', 'convert', 'compare', 'map', 'info')
            n = lambda: pick(*names, *('r%d' % i for i in range(4)))
            new = 'r%d' % rnd.randrange(4)
            o = ','.join(filter(None, (pick('', 'cluster_size=' + pick('512', '1k', '4k', '32k', '256k', '2M')), pick('', '', 'compat=' + pick('0.10', '1.1')), pick('', '', 'lazy_refcounts=on'),
                                       pick('', '', 'refcount_bits=' + pick('1', '4', '16', '64')), pick('', '', 'extended_l2=on'), pick('', '', '', 'preallocation=metadata'))))
            o = ['-o', o] if o else []
            if what == 'create':
                back = pick([], [], ['-b', n(), '-F', pick('raw', 'qcow2')])
                some.append(['create', '-f', 'qcow2', *o, *back, new, str(rnd.randrange(1, 1 << rnd.randrange(1, 26)))])
            elif what == 'convert':
                some.append(['convert', *pick([], ['-p']), *pick([], [], ['-S', pick('0', '512', '2k', '1M')]), *pick([], [], ['-W', '-m', '1']), *pick([], ['-O', 'qcow2', *o, *pick([], ['-c'])]), n(), new])
            elif what == 'compare':
                some.append(['compare', *pick([], ['-s'], ['-p']), n(), n()])
            else:
                some.append([what, *pick([], ['--output=json']), n()])
        yield 'random %d' % r, some


def same(x, y):
    """Reads only what is not a hole: some of the files say that they have terabytes."""
    with open(x, 'rb') as a, open(y, 'rb') as b:
        size = os.fstat(a.fileno()).st_size
        if size != os.fstat(b.fileno()).st_size: return False
        at = 0
        while at < size:
            begins = []
            for f in (a, b):
                try: begins.append(os.lseek(f.fileno(), at, os.SEEK_DATA))
                except OSError: begins.append(size)
            at = min(begins) & ~4095
            if at < size:
                n = 1 << 20
                if os.pread(a.fileno(), n, at) != os.pread(b.fileno(), n, at): return False
                at += n
        return True


def prepare(theirs, folder, rnd):
    io = os.path.join(os.path.dirname(theirs), 'qemu-io')
    def img(*a): subprocess.run([theirs, *a], cwd=folder, check=True, stdout=subprocess.DEVNULL)
    def write(name, fmt, size, count, *more):
        cmds = list(more)
        for _ in range(count):
            at = rnd.randrange(size // 512) * 512
            n = min(rnd.choice((512, 4096, 65536, 100352, 1 << 20)), size - at)
            cmds += ['-c', rnd.choice(['write -P %d' % rnd.randrange(1, 255), 'write -P %d' % rnd.randrange(1, 255), 'write -z', 'write -z -u', 'write -P 0', 'discard']) + ' %d %d' % (at, n)]
        subprocess.run([io, '-f', fmt, *cmds, name], cwd=folder, check=True, stdout=subprocess.DEVNULL)
    M = 1 << 20
    img('create', '-f', 'raw', 'a.raw', '9M'); write('a.raw', 'raw', 9 * M, 14)
    img('convert', '-O', 'qcow2', 'a.raw', 'a.qcow2'); write('a.qcow2', 'qcow2', 9 * M, 4)
    img('create', '-f', 'qcow2', '-b', 'a.qcow2', '-F', 'qcow2', 'top.qcow2', '12M'); write('top.qcow2', 'qcow2', 12 * M, 10)
    img('create', '-f', 'qcow2', 'small.qcow2', '1M'); write('small.qcow2', 'qcow2', M, 5)
    img('convert', '-c', '-O', 'qcow2', 'a.raw', 'packed.qcow2')
    img('create', '-f', 'qcow2', 'zero.qcow2', '9M')
    img('create', '-f', 'qcow2', '-o', 'compat=0.10,cluster_size=4k', 'v2.qcow2', '5M'); write('v2.qcow2', 'qcow2', 5 * M, 8)
    img('create', '-f', 'qcow2', '-o', 'extended_l2=on', 'ext.qcow2', '5M'); write('ext.qcow2', 'qcow2', 5 * M, 12)
    img('create', '-f', 'qcow2', '-o', 'preallocation=metadata', 'pre.qcow2', '5M'); write('pre.qcow2', 'qcow2', 5 * M, 3)
    img('create', '-f', 'qcow2', '-o', 'data_file=data.raw,data_file_raw=on', 'data.qcow2', '3M'); write('data.qcow2', 'qcow2', 3 * M, 5)
    img('create', '-f', 'qcow2', '-u', '-b', 'gone', '-F', 'raw', 'lost.qcow2', '1M')
    img('create', '-f', 'qcow2', 'snap.qcow2', '4M'); write('snap.qcow2', 'qcow2', 4 * M, 4); img('snapshot', '-c', 's1', 'snap.qcow2'); write('snap.qcow2', 'qcow2', 4 * M, 4); img('snapshot', '-c', 'two', 'snap.qcow2')
    img('create', '-f', 'qcow2', 'bits.qcow2', '4M'); img('bitmap', '--add', '-g', '32k', 'bits.qcow2', 'b0'); img('bitmap', '--add', '--disable', 'bits.qcow2', 'b1')
    img('convert', '-c', '-O', 'qcow2', '-o', 'compression_type=zstd', 'a.raw', 'zstd.qcow2')
    def put(name, data):
        with open(os.path.join(folder, name), 'wb') as f: f.write(data)
    put('odd.raw', b'x' * 70001); put('empty.raw', b''); put('random.bin', rnd.randbytes(200000))
    whole = open(os.path.join(folder, 'small.qcow2'), 'rb').read()
    put('bad.qcow2', whole[:4] + b'\0\0\0\x09' + whole[8:]); put('cut.qcow2', whole[:50])


def main():
    p = argparse.ArgumentParser()
    p.add_argument('theirs'); p.add_argument('ours'); p.add_argument('--rounds', type=int, default=30); p.add_argument('--seed', type=int, default=1); p.add_argument('--only', default='')
    a = p.parse_args()
    rnd = random.Random(a.seed)
    work = tempfile.mkdtemp(prefix='img-')
    os.mkdir(work + '/bin'); os.symlink(a.ours, work + '/bin/qemu-img'); os.mkdir(work + '/base')
    prepare(a.theirs, work + '/base', rnd)
    good = bad = usage = same_file = other_layout = 0
    kinds = {}
    begun = time.monotonic()
    for title, some in orders(rnd, a.rounds):
        if a.only and not any(title.startswith(o) for o in a.only.split(',')): continue
        sides = [work + '/theirs', work + '/ours']
        fresh = lambda: [(shutil.rmtree(s, ignore_errors=True), subprocess.run(['cp', '-a', '--sparse=always', work + '/base', s], check=True)) for s in sides]
        fresh()
        fails = 0
        for number, order in enumerate(some):
            if not title.startswith('random'):
                for s in sides:
                    for f in ('x', 'out', 'out.data', 'd.raw'):
                        if os.path.exists(s + '/' + f) and not (f == 'd.raw' and False): os.remove(s + '/' + f)
            said = [None, None]
            for side in ((0, 1) if number % 2 else (1, 0)):
                tool = [a.theirs, work + '/bin/qemu-img'][side]
                try:
                    r = subprocess.run([tool, *order], cwd=sides[side], capture_output=True, timeout=60, env={**os.environ, 'LC_ALL': 'C', 'RUST_BACKTRACE': '0'})
                    said[side] = [r.returncode, r.stdout, r.stderr]
                except subprocess.TimeoutExpired:
                    said[side] = ['too long', b'', b'']
            clean = []
            for code, out, err in said:
                for find, put in ROOM: out = find.sub(put, out)
                err = re.sub(rb'#block\d+', b'#block', err)
                # The original opens some images twice, and warns each time.
                warn = b'WARNING: Image format was not specified'
                if err.count(warn) > 1: err = err[err.rindex(warn):]
                # How often a commit says how far it is depends on the clock.
                if order[0] == 'commit': out = re.sub(rb'(?: {4}\([\d.]+/100%\)\r)+', b'...', out)
                clean.append((code, out, err))
            why = None
            if clean[0] != clean[1]:
                if clean[0][0] == clean[1][0] == 1 and USAGE.search(clean[0][2]) and USAGE.search(clean[1][2]) and clean[0][1] == clean[1][1]: usage += 1
                else: why = 'answers'
            # What is left: every file has to read the same, and the check of the original has to be content.
            for f in sorted(set(os.listdir(sides[0])) | set(os.listdir(sides[1]))):
                x, y = (s + '/' + f for s in sides)
                if not (os.path.exists(x) and os.path.exists(y)):
                    why = (why or '') + ' only-one-has-' + f; continue
                if same(x, y): same_file += 1; continue
                if f in ('bad.qcow2', 'cut.qcow2'): why = (why or '') + ' changed-' + f; continue
                other_layout += 1
                if f == 'data.qcow2':
                    # The file with its data is looked for from where the tool is called.
                    read = [subprocess.run([a.theirs, 'convert', '-O', 'raw', f, 'plain'], cwd=s, capture_output=True) for s in sides]
                    if read[0].returncode != read[1].returncode: why = (why or '') + ' content-of-' + f + ' ' + repr(read[1].stderr)
                    # An amend may have named a file that is not there.
                    if read[0].returncode or read[1].returncode: continue
                    if not same(sides[0] + '/plain', sides[1] + '/plain'): why = (why or '') + ' content-of-' + f
                    for s in sides: os.remove(s + '/plain')
                    c = subprocess.run([a.theirs, 'check', f], cwd=sides[1], capture_output=True)
                    if c.returncode: why = (why or '') + ' check-of-%s-%d' % (f, c.returncode)
                    continue
                c = subprocess.run([a.theirs, 'compare', '-U', x, y], capture_output=True)
                if c.returncode: why = (why or '') + ' content-of-' + f + ' ' + (c.stdout + c.stderr).decode(errors='replace').strip()
                c = subprocess.run([a.theirs, 'check', y], capture_output=True)
                if c.returncode not in (0, 63): why = (why or '') + ' check-of-%s-%d' % (f, c.returncode)
                kinds.setdefault(' '.join(order), 0)
                subprocess.run(['cp', '--sparse=always', x, y], check=True)
            if why:
                bad += 1; fails += 1
                if fails <= 25:
                    print('FAIL', title, '|', ' '.join(map(repr, order)), '|', why)
                    if clean[0] != clean[1]:
                        for who, (code, out, err) in zip(('  theirs', '  ours  '), clean): print(who, code, out[-700:], err[-500:])
                fresh()
            else: good += 1
        print('%s %s: %d orders, %d fail (%d s)' % ('ok' if not fails else 'bad', title, len(some), fails, time.monotonic() - begun), flush=True)
    print('RESULT %d good, %d bad; %d that only differ in how a wrong use is told; files: %d the same, %d with another layout' % (good, bad, usage, same_file, other_layout))
    for k in list(kinds)[:12]: print('  other layout after:', k)
    shutil.rmtree(work)
    sys.exit(1 if bad else 0)


main()
