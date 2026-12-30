# What this crate takes from others

The modules named here were taken over to Rust from files of QEMU 10.0.16 that are under the MIT licence.

The notices are as in those files, without the mail addresses of the authors. These files had one: `block/blkdebug.c`, `block/nbd.c`, `block/raw-format.c`, `block/vpc.c`, `util/qemu-option.c`, `util/qemu-progress.c`.

## `block.c`

In `src/file.rs`, `src/img/chain.rs`, `src/img/create.rs`, `src/img/rebase.rs`, `src/open.rs`.

```text
QEMU System Emulator block driver

Copyright (c) 2003 Fabrice Bellard
Copyright (c) 2020 Virtuozzo International GmbH.
```

## `block/blkdebug.c`

In `src/debug.rs`, `src/faulty.rs`, `src/open.rs`.

```text
Block protocol for I/O error injection

Copyright (C) 2016-2017 Red Hat, Inc.
Copyright (c) 2010 Kevin Wolf
```

## `block/bochs.c`

In `src/open.rs`.

```text
Block driver for the various disk image formats used by Bochs
Currently only for "growing" type in read-only mode

Copyright (c) 2005 Alex Beregszaszi
```

## `block/cloop.c`

In `src/open.rs`.

```text
QEMU Block driver for CLOOP images

Copyright (c) 2004 Johannes E. Schindelin
```

## `block/dmg.c`

In `src/open.rs`.

```text
QEMU Block driver for DMG images

Copyright (c) 2004 Johannes E. Schindelin
```

## `block/file-posix.c`

In `src/file.rs`, `src/img/create.rs`.

```text
Block driver for RAW files (posix)

Copyright (c) 2006 Fabrice Bellard
```

## `block/io.c`

In `src/faulty.rs`, `src/img/chain.rs`.

```text
Block layer I/O functions

Copyright (c) 2003 Fabrice Bellard
```

## `block/nbd.c`

In `src/nbd/client.rs`, `src/nbd/remote.rs`.

```text
QEMU Block driver for NBD

Copyright (c) 2019 Virtuozzo International GmbH.
Copyright Red Hat
Copyright (C) 2008 Bull S.A.S.
    Author: Laurent Vivier

Some parts:
   Copyright (C) 2007 Anthony Liguori
```

## `block/qapi.c`

In `src/img/info.rs`.

```text
Block layer qmp and info dump related functions

Copyright (c) 2003-2008 Fabrice Bellard
```

## `block/qcow.c`

In `src/open.rs`.

```text
Block driver for the QCOW format

Copyright (c) 2004-2006 Fabrice Bellard
```

## `block/qcow2-cluster.c`

In `src/qcow2/amend.rs`, `src/qcow2/create.rs`, `src/qcow2/image.rs`, `src/qcow2/tables.rs`.

```text
Block driver for the QCOW version 2 format

Copyright (c) 2004-2006 Fabrice Bellard
```

## `block/qcow2-refcount.c`

In `src/img/measure.rs`, `src/qcow2/amend.rs`, `src/qcow2/check.rs`, `src/qcow2/check/rebuild.rs`, `src/qcow2/create/plan.rs`, `src/qcow2/refs.rs`, `src/qcow2/snapshot.rs`, `src/qcow2/tables.rs`.

```text
Block driver for the QCOW version 2 format

Copyright (c) 2004-2006 Fabrice Bellard
```

## `block/qcow2-snapshot.c`

In `src/qcow2/check.rs`, `src/qcow2/snapshot.rs`.

```text
Block driver for the QCOW version 2 format

Copyright (c) 2004-2006 Fabrice Bellard
```

## `block/qcow2.c`

In `src/img/amend.rs`, `src/img/create.rs`, `src/img/info.rs`, `src/img/measure.rs`, `src/qcow2/amend.rs`, `src/qcow2/check.rs`, `src/qcow2/create.rs`, `src/qcow2/format.rs`, `src/qcow2/image.rs`, `src/qcow2/resize.rs`, `src/qcow2/settings.rs`.

```text
Block driver for the QCOW version 2 format

Copyright (c) 2004-2006 Fabrice Bellard
```

## `block/raw-format.c`

In `src/img/measure.rs`, `src/open.rs`, `src/raw.rs`.

```text
BlockDriver implementation for "raw" format driver

Copyright (C) 2010-2016 Red Hat, Inc.
Copyright (C) 2010, Blue Swirl
Copyright (C) 2009, Anthony Liguori

Author:
  Laszlo Ersek
```

## `block/vmdk.c`

In `src/open.rs`.

```text
Block driver for the VMDK format

Copyright (c) 2004 Fabrice Bellard
Copyright (c) 2005 Filip Navara
```

## `block/vpc.c`

In `src/open.rs`.

```text
Block driver for Connectix / Microsoft Virtual PC images

Copyright (c) 2005 Alex Beregszaszi
Copyright (c) 2009 Kevin Wolf
```

## `blockjob.c`

In `src/jobs/job.rs`.

```text
QEMU System Emulator block driver

Copyright (c) 2011 IBM Corp.
Copyright (c) 2012 Red Hat, Inc.
```

## `job-qmp.c`

In `src/jobs/job.rs`.

```text
QMP interface for background jobs

Copyright (c) 2011 IBM Corp.
Copyright (c) 2012, 2018 Red Hat, Inc.
```

## `job.c`

In `src/jobs/job.rs`.

```text
Background jobs (long-running operations)

Copyright (c) 2011 IBM Corp.
Copyright (c) 2012, 2018 Red Hat, Inc.
```

## `monitor/fds.c`

In `src/sets.rs`.

```text
QEMU monitor file descriptor passing

Copyright (c) 2003-2004 Fabrice Bellard
```

## `qemu-img.c`

In `src/img/amend.rs`, `src/img/bench.rs`, `src/img/bitmap.rs`, `src/img/check.rs`, `src/img/commit.rs`, `src/img/compare.rs`, `src/img/convert.rs`, `src/img/create.rs`, `src/img/dd.rs`, `src/img/disk.rs`, `src/img/help.rs`, `src/img/info.rs`, `src/img/map.rs`, `src/img/measure.rs`, `src/img/mod.rs`, `src/img/rebase.rs`, `src/img/resize.rs`, `src/img/snapshot.rs`, `src/img/sparse.rs`, `src/options/create.rs`.

```text
QEMU disk image utility

Copyright (c) 2003-2008 Fabrice Bellard
```

## `util/cutils.c`

In `src/img/info.rs`, `src/options/number.rs`.

```text
Simple C functions to supplement the C library

Copyright (c) 2006 Fabrice Bellard
```

## `util/osdep.c`

In `src/file.rs`.

```text
QEMU low level functions

Copyright (c) 2003 Fabrice Bellard
```

## `util/qemu-option.c`

In `src/options/create.rs`, `src/options/number.rs`, `src/options/opts.rs`.

```text
Commandline option parsing functions

Copyright (c) 2003-2008 Fabrice Bellard
Copyright (c) 2009 Kevin Wolf
```

## `util/qemu-progress.c`

In `src/img/progress.rs`.

```text
QEMU progress printing utility functions

Copyright (C) 2011 Jes Sorensen
```

The licence of `block.c`, `block/blkdebug.c`, `block/bochs.c`, `block/cloop.c`, `block/dmg.c`, `block/file-posix.c`, `block/io.c`, `block/nbd.c`, `block/qapi.c`, `block/qcow.c`, `block/qcow2-cluster.c`, `block/qcow2-refcount.c`, `block/qcow2-snapshot.c`, `block/qcow2.c`, `block/raw-format.c`, `block/vmdk.c`, `block/vpc.c`, `blockjob.c`, `job-qmp.c`, `job.c`, `monitor/fds.c`, `qemu-img.c`, `util/cutils.c`, `util/osdep.c`, `util/qemu-option.c`, `util/qemu-progress.c`:

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

# From a library

The circuits of the S-boxes in `src/crypto/serpent.rs` are those of the crate `serpent` 0.6.0 of RustCrypto, which is under the MIT licence or Apache-2.0:

```text
Copyright (c) 2019-2024 The RustCrypto Project Developers
Copyright (c) 2019 Jonathan Serra

Permission is hereby granted, free of charge, to any
person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the
Software without restriction, including without
limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software
is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice
shall be included in all copies or substantial portions
of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF
ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
```
