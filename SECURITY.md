# Security

## Report a flaw

Please do not open a public issue for a flaw of security. Write it here, where only whoever maintains Oxhive can read it:

**[Report a vulnerability](https://github.com/jaimemartinez/oxhive/security/advisories/new)**

You need a GitHub account. What helps most:

- which version, or which commit
- what somebody needs to use it: only the network, an account and with which role, or a machine of their own
- the steps to see it, and what you expected instead

Try it only on a node of yours. If your report has passwords, keys or data of somebody, take them out first.

We answer there, and correct it before it is told in public. If you want, the notice carries your name.

## Which versions are corrected

Only the newest one. How a node receives corrections is in [Updates](docs/UPDATES.md).

## What protects a node

[Hardening](docs/guide/55-hardening.md) says what Oxhive closes by itself, what it does not close, and what you should do. How machines are locked in is in
[Confinement](docs/CONFINEMENT.md).

A flaw in QEMU, in the kernel or in another program of Debian is better reported to whoever makes it. If Oxhive makes it worse, tell us too.
