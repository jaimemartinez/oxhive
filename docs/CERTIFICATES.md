# Certificates for HTTPS

With `--https`, Oxhive makes a self-signed certificate, uses yours (`--https-cert` and `--https-key`), or gets one by
itself from an authority that speaks ACME (RFC 8555), such as Let's Encrypt or one of your own, and renews it.

```sh
oxhive-vm serve --https 0.0.0.0:443 --https-name node.example.com \
  --https-acme https://authority.example.com/directory --https-acme-agree
```

| Option | Variable | What it is |
| --- | --- | --- |
| `--https-name` | `OXHIVE_HTTPS_NAME` | The names, up to 20, separated by commas |
| `--https-acme` | `OXHIVE_HTTPS_ACME` | The ACME address of the authority. None is chosen for you |
| `--https-acme-agree` | `OXHIVE_HTTPS_ACME_AGREE=true` | You have read its terms and accept them. If it has terms, without this Oxhive says where they are and asks for nothing |
| `--https-acme-mail` | `OXHIVE_HTTPS_ACME_MAIL` | Optional: where the authority writes if something is wrong |
| `--https-acme-ca` | `OXHIVE_HTTPS_ACME_CA` | The certificate of a private authority, to trust its address |
| `--https-acme-http` | `OXHIVE_HTTPS_ACME_HTTP` | Prove the names without encryption, for example at `0.0.0.0:80`; or at a socket, with its whole path, which something else leads port 80 to |

## What the authority has to reach

It checks that each name leads to this node:

- through **port 443** of the name, which has to lead to the address of `--https`; or
- through **port 80** with `--https-acme-http`. Oxhive listens there only while it asks for a certificate, and answers
  only to that check.

A public authority has to be able to come from the Internet. For a node that only the inner network reaches, use a
private authority, or your own files: proving a name through DNS, which certificates with `*` need, is not supported.
Nor are addresses instead of names, nor authorities that ask for an account made beforehand.

## When it is renewed, and when it fails

- It is asked for again when a third of its life is left, and changed without a restart.
- Until the first one comes, or if the last one ended, the self-signed one is in use.
- If it fails, the one there was stays and the log says why. It is tried again after 5 minutes, 20, 80 and so on up to 12
  hours, or later if the authority says so. A restart does not begin the count again, because authorities refuse whoever insists;
  a change of these options does.
- One that is about to expire is warned about in the log.
- The authority can be on the Internet, in the network or in the node itself. An address that no server has, such as those kept for
  examples (`192.0.2.1`), is not asked, and the page says which one it was.

In **Nodes, Certificate**, an administrator of the node sees the certificate, its names and its fingerprint; when it is
renewed; and, if the last try failed, why. **Try now** asks without waiting for the next try, for example after correcting
a name. It is there only while a certificate is due, works once a minute, and waits if the authority asked to.

What comes is only used if it is for our key and our names, and valid now. The keys are in `tls/acme`, which only the user of
the service can read. The account is a key made for that authority, and another authority gets another one.

The protocol is in `crates/oxhive-vm/src/tls/acme.rs`; the signatures and hashes are of libraries.

## With the package

The service of the package has no privileges, so it cannot open ports below 1024. systemd opens port 80 for it, only for
the check, and HTTPS stays where it is, for example on 8443:

```sh
sudo systemctl enable --now oxhive-acme.socket
```

and in the `args` of the module `vm`: `"--https-acme-http", "/run/oxhive/acme.sock"`. Port 80 of the name has to lead to this
node. Outside of the minutes in which a certificate is asked for, nobody answers there.

That socket is in a folder that only the service can write, so no other user of the node can answer in its place and get
a certificate for its name. With a proxy of your own in front, an address and port such as `127.0.0.1:8402` also works, but
any local user could listen there while Oxhive does not: keep it for nodes where only administrators log in.

The machines run as the same user as the service. Those permissions do not stop a QEMU that its guest has taken over: only
the [confinement](CONFINEMENT.md) of each QEMU does, on nodes where its level is full.

To have the pages on port 443, send that port of the name to the one of `--https` in the router or the firewall; then
`oxhive-acme.socket` is not needed. Giving the service the capability to open it (`CAP_NET_BIND_SERVICE`) is not
advised: the machines start from it and would inherit it.

## With several nodes

**Each node has its own name and its own certificate**, also in a cluster. Each one is configured apart, asks for its own,
and has its own key and account: nothing of this is copied between nodes, so a node that is broken into gives away only
its own name. The page of the certificate of another node can be opened from the first one, if it may manage it as administrator.

- One name for all of them, which leads now to one and now to another, does not work with this: the authority may arrive
  at a node that did not ask. For that, put a proxy in front with the certificate, or give every node the same files.
- A certificate can have several names, but all of them have to lead to that node.
- Authorities limit how many certificates they give for a domain: with many nodes, look at their limits before.
- The nodes, and the cluster, talk to each other with keys of their own that this does not touch. If the one of HTTPS
  ends, pairing, moving machines and high availability go on.

## What was tried

It has been tried with an authority made for the tests, which checks each signature and comes to look at the proof; and
with Pebble 2.10.3, the server for tests of Let's Encrypt, which refuses some good requests on purpose
(`crates/oxhive-vm/tests/real/acme.py`): the terms, two names in one certificate, both ports, a renewal without a
restart, a name that could not be proved, and asking again by hand once it could.

Pebble also came through a socket, with the same program of systemd that the package uses. In a clean Debian 13, the two
units of the package led port 80 to `/run/oxhive/acme.sock`, and closed it when the package was removed; there it was a
small server that answered, not an authority that asked. No public authority has been asked.
