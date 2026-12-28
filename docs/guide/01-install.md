# Install it

[Español](es/01-install.md)

At the end of this chapter you will have the page of Oxhive open in your browser, with an encrypted connection, a password that only you
know and a second factor. You need to know what a [node and a machine](00-ideas.md) are, and to be able to open a terminal in a Linux and copy commands in it.

> **Careful.** Oxhive is at an early stage. Use a computer that has nothing you would miss.

## What computer you need

| | At least | Better |
|---|---|---|
| Processor | 64 bits, Intel or AMD, with virtualization (Intel calls it VT-x, AMD calls it AMD-V) | One with more cores: the machines share them |
| Memory | 4 GiB | 16 GiB or more. It is what runs out first |
| Drive | 40 GiB free | An SSD, and a second drive for the backups |
| System | Ubuntu 24.04 or Debian 13, or a later one. Those before them have a QEMU that is too old | Ubuntu 24.04, which is where it has been tried most |

The first column is what you need to follow this guide with one or two small Linux machines, not a limit of the program.

Look whether your processor has virtualization, and whether it is turned on:

```sh
ls -l /dev/kvm
```

If it answers with a line, it is. If it says `No such file or directory`, it is nearly always turned off in the settings of the computer, which you
open when it starts, with a key such as `F2` or `Del`. Look there for "Virtualization", "VT-x" or "SVM", and turn it on. Without it the machines
also run, but so slowly that you will not want to use them.

There is an image that installs Oxhive in an empty computer, but it has not been tried on real ones and is not published. For now it is installed on
a Linux that already works.

### If the drive of the node fails

Oxhive does not make a mirror of two drives, and it does not say when one of the two of a mirror fails. With one drive, if it fails the node does not start, and the machines that were only on it are lost. There are three ways to be ready for that day:

- **A mirror made before.** A RAID card can make it, or the installer of your Linux. Turn on the warnings of the card or of the server, because Oxhive gives none. The RAID that some motherboards offer without a card does not count.
- **[Backups](30-backups.md)** on another drive or, better, in another computer. You install again on a new drive, and restore.
- **Several nodes**, with [high availability](62-high-availability.md) and the disks on a shared drive.

A mirror does not take the place of backups: what is deleted by mistake is deleted on both drives.

## Make the package and install it

There is no package to download yet: you make it from the source, once. With a processor of four cores it took eight minutes from the first command to
the last. It takes about 4 GiB of drive, of which 3 are only for building and can be freed afterwards.

**1.** Install what is needed to build it.

```sh
sudo apt update
sudo apt install git curl build-essential pkg-config python3
```

`sudo` asks for your password, and shows nothing while you write it. `apt` lists what it is going to bring and asks
`Continue? [Y/n]`. Press Enter: the capital letter is what it takes if you write nothing.

And Rust, the language it is written in, as [its page](https://rustup.rs) says:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

It asks how to install it. Press Enter, which is the standard way.

**2.** Get the source and build it.

```sh
git clone https://github.com/jaimemartinez/oxhive.git
cd oxhive
cargo build --release --locked
packaging/build-deb.sh
```

The last command leaves the package in `target/deb`.

**3.** Install it. This brings QEMU too, which is what runs the machines.

```sh
sudo apt install ./target/deb/oxhive_*.deb
```

At the end it may add a note, `Download is performed unsandboxed as root`. It is not a fault: it only says that the package was in your own folder.

**4.** See that it runs.

```sh
oxhive status
```

```text
MODULE               STATE          PID   RESTARTS  LAST EXIT
vm                   running      12063          0  -
watch                running      12064          0  -
advice               running      12066          0  -
far                  running      12065          0  -
```

Each line is a **module**, a program of Oxhive that does one job. `vm` is the one that runs the machines and gives the page.

If you use the page from the same computer, it is already at `http://127.0.0.1:8080`. From another computer it does not answer yet, on purpose.

## A terminal in the node

Most of what you do is done in the page. For the rest, this guide says "in a terminal of the node". That is where you have been typing now. There are two ways
of having one:

- At the screen and the keyboard of the node itself, with your user of its Linux.
- From another computer, by SSH: `ssh YOU@ADDRESS`, with that same user and the address of the node. Ubuntu Server asks when it is installed
  whether you want it. If it does not answer, `sudo apt install openssh-server` in the node.

That user is not the one of the page. `admin`, which you will see in a moment, exists only in Oxhive.

## Two doors

![Port 8080 only answers to the node itself. Port 8443 is encrypted, and is the one for other computers](img/01-doors.svg)

A **port** is a number that says which program of a computer a connection is for. Oxhive opens 8080 only for the node itself, because what goes through it is not
encrypted: on a network, others could read your password.

For the rest there is **HTTPS**, the encrypted one, at the port that you choose. Turn it on.

**1.** Open the settings of the service.

```sh
sudo nano /etc/oxhive/oxhive.toml
```

**2.** In the part of the module `vm`, add the address to `args`, so that it is like this. `0.0.0.0` means "from any network of this computer".

```toml
[[modules]]
name = "vm"
command = "oxhive-vm"
args = ["serve", "--https", "0.0.0.0:8443"]
health_url = "http://127.0.0.1:8080/healthz"
```

`nano` is an editor for the terminal: you move with the arrows and write. To save, press `Ctrl+O` and then Enter. To leave, `Ctrl+X`.

**3.** Apply it. The machines that are running do not notice.

```sh
sudo systemctl restart oxhive
```

**4.** Look at the first password and at the fingerprint. The **fingerprint** is a long number that belongs to the certificate of your node and to no other.

```sh
sudo cat /var/lib/oxhive/logs/vm.log
```

```text
Oxhive at http://127.0.0.1:8080  (data: /var/lib/oxhive)
First start. User: admin  Password: …
Write it down: it will not be shown again. Change it in "My account".
…
Oxhive at https://0.0.0.0:8443  self-signed certificate; the browser will warn, so check that it shows this fingerprint
  SHA-256 8C:71:C5:E3:95:C3:4F:F2:…
```

## The first entry

**1.** From your computer, open `https://ADDRESS:8443`, with the address of the node. If you do not know it, `ip -brief address` in the node says it.

**2.** The browser warns that it does not trust the certificate. It is right to: nobody that it knows has signed it, because the node made it
itself. It cannot tell your node from somebody who pretends to be it. You can: open the certificate in the warning, look for "SHA-256", and compare it with
the one in the log. If they are the same, go on. If not, do not write your password there.

You do it once for each browser. The certificate lasts a bit over two years, and then there is a new one with another fingerprint.

**3.** Log in with `admin` and the password of the log.

![The first screen asks for the user and the password](img/01-login.png)

**4.** Click your name, above at the right, then **My account**, and **Change password**. It needs 10 characters at least. A sentence of four or five words is
easier to remember than a word with symbols, and harder to guess. The password of the log is no longer valid after this.

## The second factor

With a **second factor**, whoever steals your password cannot enter: they also need something that you have, such as your phone. The page of Oxhive can
delete every machine, so turn it on.

You need an authenticator app in your phone. Any one that gives codes of six digits is good.

**1.** In **My account**, beside **Second factor**, click **Turn on**, and write your password.

**2.** Oxhive shows a key. Write it in the app, as an account "by time" with six digits. The page has no QR code. If you are
reading the page on the phone itself, **open it on this device** takes it to the app.

![The key to write in the app, and the field for the code that the app gives back](img/01-second-factor.png)

**3.** Write the code that the app shows. Until you do, nothing changes, so a key that was copied wrong does not leave you out.

**4.** Oxhive shows the **recovery codes**. Each one gets you in once if you lose the phone. Keep them on paper or in your password
manager, not in the phone. They are not shown again.

From now on it asks for a code after the password. [Second factor and passkeys](53-second-factor-and-passkeys.md) explains the other way, which is
quicker: your fingerprint or a security key.

## Which certificate

The one that the node makes itself is enough at home. With several people it is better that no browser warns, because whoever gets used to going past a
warning goes past the bad one too.

![Without a name, the one it makes itself. With a name that the Internet reaches, one from an authority. If not, your own files](img/01-certificate.svg)

| You have | You add to `args` |
|---|---|
| Nothing special | Nothing |
| Your own files | `"--https-cert", "FILE.pem", "--https-key", "KEY.pem"`. They are read again when they change |
| A name that the Internet reaches | `"--https-name", "node.example.com", "--https-acme", "ADDRESS", "--https-acme-agree"`, with the address that the authority gives for ACME |

With the last one, the node asks for the certificate and renews it by itself. The authority comes to look at port 443 of that name, so your router has to lead that port to
the 8443 of the node. If port 80 is easier for you, there is a way for it too. **Nodes**, **Certificate** shows which one is in use, when it ends and, if it could not be renewed,
why. [Certificates for HTTPS](../CERTIFICATES.md#with-the-package) has the details, and the way by port 80.

If it could not be renewed, the node tries again by itself: after 5 minutes, after 20, after 80, and so on up to 12 hours. Meanwhile the one that you had goes on. When you have corrected what it says, for
example a name that did not lead to your node, press **Try now** there instead of waiting. The button is there only while a certificate is due. It works once a
minute, because authorities refuse whoever insists, and it waits longer if the authority asked for that.

## Where everything is

| What | Where |
|---|---|
| Programs | `/usr/lib/oxhive`, and the command `oxhive` |
| Settings of the services | `/etc/oxhive/oxhive.toml` |
| Machines, discs, backups and logs | `/var/lib/oxhive` |
| Messages of the service | `sudo journalctl -u oxhive` |

And the options that this chapter used, all of them of the module `vm`:

| Option | What it does | If you say nothing |
|---|---|---|
| `--listen` | The address without encryption, for the node itself | `127.0.0.1:8080` |
| `--https` | The encrypted address, for other computers | None |
| `--https-cert`, `--https-key` | Your own certificate and its key | One made by the node |
| `--https-name` | A name for the certificate. It can be repeated | The names and addresses of the node |
| `--https-acme`, `--https-acme-agree` | The authority to ask, and that you accept its terms | None is asked |
| `--https-acme-mail`, `--https-acme-ca`, `--https-acme-http` | For special cases of the authority | [They are explained here](../CERTIFICATES.md) |
| `--plain-http-behind-proxy` | Lets `--listen` be reached from outside, only for an HTTPS proxy of yours in front | Not allowed |
| `--data` | The folder with everything | `/var/lib/oxhive` in the package |

Some services come turned off, because not everybody needs them. Each one is turned on in its chapter: [containers](18-containers.md),
[networks](41-networks-of-a-node.md), [LVM and ZFS](21-locations.md) and [folders of the node](17-folders-of-the-node.md).

## To take it away

```sh
sudo apt remove oxhive
```

The programs go. The machines that were running go on running, and nothing in `/var/lib/oxhive` is deleted: if you install it again, everything is there.
Shut the machines down before, if you do not want that. To delete everything, delete that folder yourself afterwards.

## What goes wrong

| You see | What to do |
|---|---|
| The browser says that it cannot connect | HTTPS is not on, or a firewall is in the way. In the node, `ss -ltn` has to show the port 8443. If the node uses `ufw`, `sudo ufw allow 8443/tcp` |
| "Too many attempts; wait a few minutes" | The password was wrong several times from your address. Wait |
| "The password must have at least 10 characters" | Choose a longer one |
| "stop Oxhive first: it is using this data folder" | The command of below was run with the service on. Stop it first |
| `cc` or a library missing while it builds | The first step was skipped |

**You lost the password, or the phone and the recovery codes.** In the node:

```sh
sudo systemctl stop oxhive
sudo -u oxhive /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
sudo systemctl start oxhive
```

It asks for the new password, and here it is seen while you write it: look who is behind you. The machines go on meanwhile. Whoever can do this is `root` in the node, and so already owned everything in it.

## Try it

**1.** Restart the service while you have the page open. What happens to the page, and what would happen to a machine?

<details><summary>Answer</summary>

`sudo systemctl restart oxhive`. The page says "No connection to Oxhive" and since when, and then asks you to log in again. A machine would go on running: it is
a program apart, and Oxhive finds it again when it comes back.

</details>

**2.** From another computer, open `http://ADDRESS:8080`. Why does it not work?

<details><summary>Answer</summary>

That door is only for the node itself, because it is not encrypted. It is not a fault, and it does not have to be corrected.

</details>

## To know more

- [The first machine](02-first-machine.md) is the next chapter.
- [The Linux package](../../packaging/README.md): what each service does and with which permissions.
- [Hardening](55-hardening.md): what to close before others use it.
