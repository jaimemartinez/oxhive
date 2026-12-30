# The node where the trials run

Oxhive is given out as an image with Debian 13, and GitHub has no computer with it. So the steps of a job run inside a virtual machine that has
the system of that image: the same packages of the same day (`packaging/iso/day`), with its kernel, its settings and what it leaves out, without
our package, which each trial installs. Both read `packaging/iso/system.sh`. The machine has KVM, so it starts machines of its own.

A job needs this:

```yaml
    runs-on: ubuntu-24.04
    defaults: { run: { shell: 'python3 packaging/debian/node.py run {0}' } }
    steps:
      - uses: actions/checkout@...
      - uses: ./packaging/debian
      - run: uname -r   # that of Debian 13, and so is every other step
```

- The folder of the repository, that of the runner (`$RUNNER_TEMP`) and the versions of node of `actions/setup-node` are the same inside and outside,
  so `actions/download-artifact` and `actions/upload-artifact` work as always with what is there. `$GITHUB_ENV`, `$GITHUB_PATH` and `$GITHUB_OUTPUT` too.
- What a step writes in other places stays inside. `env: { TAKE_OUT: '/var/tmp/trial/*.png /var/tmp/trial/*.log' }` in the job copies those files to the
  same place outside after each step, also after one that fails.
- A step that has to run outside says `shell: bash`, and why.
- The steps are of the user `runner`, with `sudo`, as outside. The packages of the image are there; what else a trial needs, it installs with `apt-get`.
- In Debian 13 `/tmp` is in memory, where a file cannot be marked so that each write is kept, and no node has its disks there. The steps have
  `TMPDIR=/var/tmp`, which is on the drive; `sudo` does not pass it on.
- `with: { shallow: true }` gives a container with Debian 13 instead, over the kernel of the computer of GitHub. It is only for what is measured in
  time: the machines of the node are one level deeper than those of a real server, and in them each new program takes some ten times longer to start. What a
  document says of time names which of the two it was. Nothing is proved there.
- Which processor GitHub gives cannot be chosen, and it counts: the same Debian 13 reaches its login inside of the node in 86 s with an Intel, and in more than
  300 with an AMD (EPYC 9V74), or 211 before Linux begins (EPYC 7763). Neither waiting awake in the computer outside nor a node without mitigations changed it. The node says in `/run/trial-slow` how many times longer to wait for a system than in a computer of its own, and the waits of
  `packaging/trial` look at it. What is measured never does, so a figure is not better for it.
- `packaging/debian/zfs.sh` installs ZFS as Debian gives it, which is built in some minutes.
- `packaging/debian/kernel.sh guest OUT.iso [MODULE]...` makes the disc of the small guest with the kernel of the node.
- If the node stops, or says nothing for five minutes, the step fails with the last lines of its console. Nothing waits for it.
- The steps come in by a port that is not of the network: a trial can take away the firewall, the network or SSH.

The system is made once for each day of the archive and each change of its files, and is kept in the cache of GitHub with its sum, which is checked
before each start. A cache of `main` is for every branch; that of a branch, only for itself.

`packaging/debian/build.sh` is for what the image takes: it builds with the compiler and the library of Debian 13 of that same day, in a container.

`packaging/debian/workflow.py IN.yml OUT.yml` writes any workflow again with its jobs in the node.

Every job says where it runs: `python3 packaging/where.py` fails if one is on the computer of GitHub without saying why.
