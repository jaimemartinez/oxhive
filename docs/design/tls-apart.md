# TLS in a program apart

Not made, and not to be made before the engine is whole. This is what was gathered on 2026-12-30, so that whoever does it does not have to ask again.

**Why.** What reads the first bytes of a stranger should have neither the memory of the guest nor its disks. TLS is much code, and it reads them before anybody has said who they are. In a small program of its own, a fault in it gives nothing but that connection.

**Not for the memory.** All of TLS in the engine is an estimated 50 to 60 KiB of the 733 that each of 40 machines writes at rest (the first is not measured; the second is). A machine that uses TLS would pay another process instead.

## The shape

The engine hands over, by a socket, the descriptor of a connection that is already open. The program does the handshake and gives back a plain socket, or the text of the error. From then on it passes the bytes. One program for all: disks over the net, monitors, character devices, screens and migration.

## What it is asked for

| What | Who needs it |
|---|---|
| Both sides, server and client; for a client, the name to check | All |
| The folder of the certificates, `verify-peer`, `sanity-check`, `priority` | All |
| Certificates, a shared key (with its user) and anonymous | Disks, character devices; anonymous, some kinds of VNC. The last two are done by OpenSSL and not by rustls |
| The password of a key goes by the socket, never in the arguments nor in the environment | All |
| To look at an object when it is made, before there is any connection, with the same texts of error as today | All: a test of QEMU compares them |
| Who may come in (`tls-authz`), by the whole name of the certificate. The rules go with the request, so that who is refused gets an alert and not a connection that closes | All |
| The name of the other side, before the first byte of data | Monitors, `query-vnc` |
| The strength of the cipher in bits | VNC with SASL |
| New certificates for new connections, without a restart | VNC |

## What has to hold

1. **TLS begins in the middle of a connection** in NBD and VNC, after words in the clear. Nothing may have been read ahead: if there is something in the buffer, the connection is refused and not handed over. Otherwise somebody in the middle could put words of their own before the encrypted ones.
2. **A connection that was cut is not a clean end.** What came without the goodbye of TLS reaches the engine as an error. A disk that is cut in the middle must never look like one that ended.
3. **The handshake has a limit of time**, there is a most of them at once, and it can be cancelled. Whoever is slow does not hold the next one.
4. **A fixed small buffer in each way.** If one side does not read, the other is not read either: the limits of the engine on what waits are worth nothing otherwise.
5. **If the program ends, only its connections do.** The machine goes on.
6. **It begins before the sandbox closes, or somebody else begins it** and the engine is told its socket. With the sandbox shut the engine can begin no program and open no file by its path.
7. The address of the other side is read before the connection is handed over.
8. Descriptors do not go through TLS: over such a monitor, `getfd` and `add-fd` say that they cannot.

## What it costs

Two more copies and two more wakes for each message, in the traffic of the disks, of the screens and of migration. It has not been measured, and it is the first thing to measure. If the kernel can do TLS (`kTLS`), the program would only do the handshake, put the keys in the socket and give back the same descriptor, with nobody in between. That needs TCP and the module of the kernel. Where it is missing, the bytes pass through the program.

It goes on only if a disk by TLS is as fast as today, or if whoever decides takes the difference for the isolation.

## What was tried to make TLS smaller where it is

- **Another library (ring).** It took out 60 KiB in each machine. Left out: it has no exchange of keys that resists a quantum computer, and rustls advises against it for that.
- **A short list in place of the table of names of AWS-LC**, put there by the linker. It worked and took out 29 KiB in each machine, of the 30 that it had to. Left out: it was not worth touching the inside of a library of ciphers.
