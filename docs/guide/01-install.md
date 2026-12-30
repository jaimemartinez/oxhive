# Install it

[Español](es/01-install.md)

At the end of this chapter an empty computer will be a node of Oxhive, and you will have its page open in your browser, with an encrypted connection, a password that
only you know and a second factor. You need to know what a [node and a machine](00-ideas.md) are. You do not need to know Linux.

Oxhive is installed with an **image**: one file with the whole system of the node, Debian 13 and Oxhive on top. You write it to a USB drive, start the computer from it and answer five
pages of questions. With an SSD, copying the system takes a minute or two.

<!-- Take out this line when the image is published, and make "the page of the download" below a link to it. -->
> **Good to know.** The image is not published yet. When it is, its download will be linked here, and the rest of the chapter is already as it will be.

> **Careful.** The installer erases the whole drive that you choose. Oxhive is also at an early stage: use a computer that has nothing you would miss.

This chapter was done with the image in virtual computers, with these same commands. It was not tried on a real server, nor were the programs that write USB drives.

## What computer you need

| | At least | Better |
|---|---|---|
| Processor | 64 bits, Intel or AMD, with virtualization (Intel calls it VT-x, AMD calls it AMD-V) | One with more cores: the machines share them |
| Memory | 4 GiB | 16 GiB or more. It is what runs out first |
| Drive | 40 GB, that can be erased whole. The installer accepts from 17 GB on, with little room for machines | An SSD, and a second drive for the backups |
| Network | A card with its cable. Wi-Fi does not serve | A fixed address |

The first column is what you need to follow this guide with one or two small Linux machines, not a limit of the program. No other system has to be installed before: the image brings its own.
You also need another computer, to write the image and to open the page.

**Turn on virtualization now**, in the settings of the computer. They open when it starts, with a key such as `F2` or `Del`. Look there for "Virtualization", "VT-x" or "SVM". Without
it the machines also run, but so slowly that you will not want to use them.

**Secure Boot** can stay on. The parts that start the node are those of Debian, with their signature.

### If the drive of the node fails

**With two drives, the installer makes a mirror of them**: both have the same, and the node goes on and starts with either one. It is the best answer, and the easiest. Two drives of the same size, connected inside the computer, serve.
[How it is chosen](#two-drives-as-a-mirror) is below, and [the day that one fails](28-the-drives-of-the-system.md) has its own chapter.

If the node has only one drive and it fails, the node does not start, and the machines that were only on it are lost. There are other ways to be ready for that day:

- **A second drive later.** The page [adds it](28-the-drives-of-the-system.md#a-node-with-one-drive) with the node running.
- **A RAID card**, that makes a mirror of two drives before you install. The installer sees them as one. Turn on the warnings of the card or of the server, because Oxhive does not say when one of the two
  fails. The RAID that some motherboards offer without a card does not count.
- **[Backups](30-backups.md)** on another drive or, better, in another computer. You install again on a new drive, and restore.
- **Several nodes**, with [high availability](62-high-availability.md) and the disks on a shared drive.

A mirror does not take the place of backups: what is deleted by mistake is deleted on both drives.

## Get the image and check it

In the page of the download there are two files: the image, `oxhive-VERSION-amd64.iso`, and `SHA256SUMS`, a text with its **sum**. The sum is a long number that changes if one letter of the file
changes. Put both in the same folder, and check that the image arrived whole. In Linux:

```sh
sha256sum -c SHA256SUMS
```

It has to say `OK` beside the name. On a Mac, the same is `shasum -a 256 -c SHA256SUMS`. In Windows, open PowerShell in that folder and compare by eye what these two write:

```text
Get-FileHash oxhive-*.iso
Get-Content SHA256SUMS
```

If they are not the same, download the image again. Do not install with it.

## Write it to a USB drive

It takes a USB drive of 1 GB or more. **Everything on it is erased.** To copy the file into the drive as you copy a photograph does not serve: it has to be written with a program.

- **Windows**: [Rufus](https://rufus.ie). In **Device** choose the USB drive, in **Boot selection** the image, and press **Start**. If it asks how to write it, choose the **DD** mode.
- **Windows, macOS or Linux**: [balenaEtcher](https://etcher.balena.io). Choose the image, choose the USB drive, and write it.
- **Linux, in a terminal**: look at the name of the USB drive with `lsblk`, such as `sdX`, and write it whole, with no number at the end.

  ```sh
  sudo dd if=oxhive-VERSION-amd64.iso of=/dev/sdX bs=4M conv=fsync status=progress
  ```

- **macOS, in a terminal**: `diskutil list` says its name, such as `disk4`.

  ```sh
  diskutil unmountDisk /dev/disk4
  sudo dd if=oxhive-VERSION-amd64.iso of=/dev/rdisk4 bs=4m
  ```

> **Careful.** `dd` asks nothing. With the name of another drive, it erases that one. Look at the size before you press Enter.

When it ends, your computer may say that it cannot read the USB drive, and offer to format it. Say no.

### Without a USB drive

- **A server with a remote card**, such as iDRAC, iLO or another with IPMI: open its console in the browser, look for the virtual CD or "virtual media", and give it the file of the image. Then
  choose to start from it. You answer from your chair.
- **A virtual machine**, to see it before you give it a computer: give it the image as a CD, a disk of 40 GB and 4 GiB of memory. For the machines of Oxhive to run inside it, the program that
  runs it has to pass on the virtualization of the processor, which is usually called "nested".

## Start from it

Plug the USB drive and the cable of the network in, switch the computer on and press the key that chooses where to start from. It is often `F12`, `F11`, `F8` or `Esc`, and the first screen usually says it. Choose
the USB drive.

![The menu of the image: install, install in text, in text by the serial port, and with simple graphics](img/01-menu.png)

After five seconds it takes the first line by itself, and nothing is written by that. The others are for when the first one does not serve:

| Line | When |
|---|---|
| **Install Oxhive** | Almost always |
| **Install Oxhive (in text)** | The same questions in text, for a computer with little memory or a strange screen |
| **Install Oxhive (in text, by the serial port)** | A server without a screen, with a cable to its serial port |
| **Install Oxhive (simple graphics, if the screen stays black)** | The first one leaves the screen black |

## Answer the questions

It is all done with the keyboard. **Tab** goes to the next field, the **arrows** choose, **Enter** goes on, and **Esc** goes back. A mouse is not needed. Until the last page nothing is written to any drive, so you can stop by
switching the computer off.

### 1. Language, keyboard and time zone

![The first page: the language, the keyboard with a field to try it, and the time zone, with Madrid chosen](img/01-language.png)

- **Language** is only that of the installer.
- **Keyboard** is also that of the screen of the node. Write some symbols in the field below, those of your password, and see that they come out right.
- **Time zone**: write your city or your country, and choose the line. It is the clock by which the automatic backups begin.

### 2. The drive

![The drives, each one with its model, size, serial number and what is on it, and none chosen](img/01-drives.png)

Each drive is shown with its model, its size, its serial number and what is on it now. None is chosen for you, and the USB drive of the installer cannot be chosen. **Everything on the one that you choose is erased. The others are
not touched.** If one is missing, connect it: it appears by itself.

If the drive has something on it, there is one page more. It says what would be lost, and asks for the last four characters of its serial number, which are above. It is so that you look at which one it is.

![A drive with Windows: its partitions are listed, and it asks for the last four characters of the serial number](img/01-not-empty.png)

If it is not the one that you thought, **Choose another drive**.

#### Two drives, as a mirror

If there is another drive that can be used, the installer asks for a second one. The one that is like the first is marked as recommended. Those that cannot go with it say why. Nothing is chosen for you.

![The second drive: only one drive, a larger one that is not empty, or one that is like the first and is recommended](img/01-second.png)

- **A second drive**: both have the same, and the node goes on if one of them fails. It is erased too, and if it has something on it, it asks for the last four characters of its own serial number.
- **Only one drive**: if it fails, the node is lost. You can add the second one later, from the page.

The smaller of the two says how much there is. Before anything is erased, the last page shows both, each one with its serial number.

![The last page: the two drives that will be erased, and those that are not touched](img/01-review-two.png)

### 3. The network

![The network: the card, with its cable, and a fixed address with its gateway and its server of names](img/01-network.png)

If there are several cards, choose the one with the cable that goes to your network. Then the address, which is where you will find the page:

- **Automatic**: your router gives it. It is enough to try, but one day it may give another.
- **Fixed**: better for a server. Write an address of your network that nobody uses, with its prefix, such as `192.0.2.10/24`; the **Gateway**, which is the address of your router; and the **DNS**, the
  server of names, which is often the router too. If you do not know them, choose **Automatic** and ask your router to give this computer always the same one.

### 4. The name and the password

![The name of the server, and the password written twice, that are the same](img/01-access.png)

The name tells this node from the others. If you are going to have several, do not repeat it.

The password needs 10 characters at least. A sentence of four or five words is easier to remember than a word with symbols, and harder to guess. **F2** shows what you write. It is the password of two users, that from now on are
apart: `admin`, who enters the page, and `root`, who enters at the screen of the node.

### 5. The last look

![The summary: the drive that is erased, the network, the name, and the button Erase and install](img/01-review.png)

Read the drive once more. **Erase and install** is the button that writes. Before it, nothing has been touched.

It prepares the drive, copies the system and reads it all again to see that the drive kept it. Do not switch it off meanwhile. If the power goes, install again from the beginning.

![Oxhive is installed: the address of the page, also as a QR code, and the button Restart](img/01-done.png)

Write the address down, take the USB drive out and press **Restart**.

## The first start

The first start takes a little longer than the next ones, because the node makes its own keys. Then its screen shows this, and it stays there:

![The screen of the node: its name, the address of its page and the fingerprint of its certificate](img/01-console.png)

The **fingerprint** is a long number that belongs to the certificate of your node and to no other. Leave it in sight: you need it now.

## The first entry

**1.** From your computer, in the same network, open the address that the screen says, such as `https://192.0.2.10:8443`. It begins with `https`.

**2.** The browser warns that it does not trust the certificate. It is right to: nobody that it knows has signed it, because the node made it
itself. It cannot tell your node from somebody who pretends to be it. You can: open the certificate in the warning, look for "SHA-256", and compare it with
the one on the screen of the node. If they are the same, go on. If not, do not write your password there.

You do it once for each browser. The certificate lasts a bit over two years, and then there is a new one with another fingerprint.

**3.** Log in with `admin` and the password that you wrote in the installer.

![The first screen asks for the user and the password](img/01-login.png)

If somebody else saw that password, change it: click your name, above at the right, then **My account**, and **Change password…**. That of `root` does not change with it.

## The second factor

With a **second factor**, whoever steals your password cannot enter: they also need something that you have, such as your phone. The page of Oxhive can
delete every machine, so turn it on.

You need an authenticator app in your phone. Any one that gives codes of six digits is good.

**1.** In **My account**, beside **Second factor**, click **Turn on…**, and write your password.

**2.** Oxhive shows a QR code. In the app, add an account and point the camera at it. Without a camera, write in the app the key that is
below, as an account "by time" with six digits. If you are reading the page on the phone itself, **open it on this device** takes it to the app.

![The QR code for the camera, the same key to write by hand, and the field for the code that the app gives back](img/01-second-factor.png)

**3.** Write the code that the app shows. Until you do, nothing changes, so a key that was copied wrong does not leave you out.

**4.** Oxhive shows the **recovery codes**. Each one gets you in once if you lose the phone. Keep them on paper or in your password
manager, not in the phone. They are not shown again.

From now on it asks for a code after the password. [Second factor and passkeys](53-second-factor-and-passkeys.md) explains the other way, which is
quicker: your fingerprint or a security key.

## A terminal in the node

Almost everything is done in the page. For the rest, this guide says "in a terminal of the node". There, you are `root`, the user of its Linux who may do everything. It is the only one that there is, so the commands of
this guide are written as they are, without `sudo`, which the node does not have. There are two ways of having one.

**At the screen and the keyboard of the node.** Press Enter if you do not see `login:`, write `root`, and then the password. Nothing is shown while you write it. Try it:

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

Each line is a **module**, a program of Oxhive that does one job. `vm` is the one that runs the machines and gives the page. To leave, write `exit`.

**From another computer, by SSH.** It comes turned off, and `root` enters by it only with a **key**, a file that takes the place of the password. You do this once.

**1.** In your computer, make a key if you have none. Press Enter to each question.

```sh
ssh-keygen -t ed25519
```

**2.** On the screen of the node, turn SSH on and let the password in for a moment:

```sh
echo 'PermitRootLogin yes' > /etc/ssh/sshd_config.d/first-key.conf
systemctl enable --now ssh
systemctl reload ssh
```

**3.** In your computer, copy the key to the node. It asks for the password of `root`.

```sh
ssh-copy-id root@192.0.2.10
```

Windows does not have that command. In PowerShell, this does the same:

```text
type $env:USERPROFILE\.ssh\id_ed25519.pub | ssh root@192.0.2.10 "mkdir -p .ssh && cat >> .ssh/authorized_keys"
```

**4.** On the screen of the node, close that door again:

```sh
rm /etc/ssh/sshd_config.d/first-key.conf
systemctl reload ssh
```

From now on, `ssh root@192.0.2.10` enters with your key, and nobody enters with a password. Files are copied with `scp` in the same way.

In a terminal, files are changed with `nano`: `nano /etc/oxhive/oxhive.toml`. You move with the arrows and write. To save, press `Ctrl+O` and then Enter. To leave, `Ctrl+X`.

## Two doors

![Port 8080 only answers to the node itself. Port 8443 is encrypted, and is the one for other computers](img/01-doors.svg)

A **port** is a number that says which program of a computer a connection is for. Oxhive opens 8080 only for the node itself, because what goes through it is not
encrypted: on a network, others could read your password. For the rest there is **HTTPS**, the encrypted one, at 8443. The image leaves both like this.

To use another port, open the file that decides it, change the 8443 and restart the service. The machines that are running do not notice.

```sh
nano /etc/systemd/system/oxhive.service.d/https.conf
systemctl daemon-reload
systemctl restart oxhive
```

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

## Install without a screen

To install several nodes, or one that nobody sits in front of, the answers go in a file. The installer looks for it when it starts, and if it is there it asks nothing.

**1.** Take a second USB drive, format it as FAT32 and give it the name `OXHIVE`, in capitals. In a virtual machine it can be a second disk or CD.

**2.** Make the **hash** of your password. It is a text that lets the node check the password, and from which it cannot be read back. In a node that you already have:

```sh
/usr/lib/oxhive/oxhive-vm hash-password
openssl passwd -6
```

The first one is for `admin`, on the page, and the second one for `root`, on the screen of the node. Without a node yet, a computer with Debian makes the first one too, after installing its package `argon2`:

```sh
argon2 "$(openssl rand -hex 8)" -id -t 2 -m 16 -p 1 -e
```

It waits for the password: write it, and press `Ctrl+D` twice, without Enter.

**3.** Write a file `oxhive.toml` in that USB drive:

```toml
language = "en"
keyboard = "us"
timezone = "Europe/Madrid"
name = "node2"
password_hash = '$argon2id$v=19$…'
root_password_hash = '$6$…'
drives = ["SN20480A7F2"]
erase = false
after = "poweroff"

[network]
address = "192.0.2.10/24"
gateway = "192.0.2.1"
dns = ["192.0.2.53"]
```

| Answer | What it is | If it is not there |
|---|---|---|
| `language`, `keyboard` | Those of the first page: `en` or `es`, and for example `us` or `es` | English, and the usual keyboard of the language |
| `timezone` | As the system calls it, or `UTC` | It stops |
| `name` | The name of the node | `oxhive-` and four letters of its card |
| `password_hash` | Of `admin`. A password in clear is refused | It stops |
| `root_password_hash` | Of `root` | Nobody enters at the screen of the node |
| `drives` | The serial number of the drive, which is on its label. With two, such as `["SN20480A7F2", "SN20480B1C9"]`, they are a mirror | It stops |
| `erase` | `true` accepts to lose what is on that drive, or on both | If there is something on it, it stops |
| `after` | `reboot`, or `poweroff` to take the USB drives out calmly | It restarts |
| `mac`, in `[network]` | The number of the network card, if there are several with a cable | The only one with a cable |
| `address`, in `[network]` | `dhcp`, or a fixed one with its prefix. Then also `gateway` and `dns` | `dhcp` |

**4.** Plug the two USB drives in and start from the one with the image. If something does not fit, it stops before writing anything, and says what on the screen and by the serial port.

Take the drive with the answers away afterwards, and erase it. The hashes do not say the password, but whoever has them can try many quickly in their own computer.

## Install again

**Installing keeps nothing of the drive that it erases**: neither the machines nor the settings. If the node only has a fault, look first at [Find a fault](80-find-a-fault.md). If you have to install:

1. If the node still starts, make a [backup](30-backups.md) of each machine on another drive, and [a copy of its settings](81-disasters.md#before-the-settings-of-each-node).
2. Install as in this chapter. If the other drives have machines or backups, look twice at which one you choose. It does not touch the others.
3. Mount those drives again, and add their [locations](21-locations.md) with the same names.
4. Put the settings back and [restore](31-restore.md#the-node-was-lost) the machines.

To change the version of Oxhive you do not install again: [Updates](71-updates.md).

## Where everything is

| What | Where |
|---|---|
| Programs | `/usr/lib/oxhive`, and the command `oxhive` |
| Settings of the services | `/etc/oxhive/oxhive.toml` |
| Machines, discs, backups and logs | `/var/lib/oxhive`, which has its own part of the drive. The system has 32 GiB, or a third of a small one |
| The address of the node | `/etc/systemd/network/10-oxhive.network` |
| Messages of the service | `journalctl -u oxhive` |
| What the installer did | `/var/log/oxhive-install.log` |

And the options of this chapter, all of them of the module `vm`. They go in its `args`, in `/etc/oxhive/oxhive.toml`:

| Option | What it does | If you say nothing |
|---|---|---|
| `--listen` | The address without encryption, for the node itself | `127.0.0.1:8080` |
| `--https` | The encrypted address, for other computers. It counts more than the file of [Two doors](#two-doors) | `[::]:8443`, from that file |
| `--https-cert`, `--https-key` | Your own certificate and its key | One made by the node |
| `--https-name` | A name for the certificate. It can be repeated | The names and addresses of the node |
| `--https-acme`, `--https-acme-agree` | The authority to ask, and that you accept its terms | None is asked |
| `--https-acme-mail`, `--https-acme-ca`, `--https-acme-http` | For special cases of the authority | [They are explained here](../CERTIFICATES.md) |
| `--plain-http-behind-proxy` | Lets `--listen` be reached from outside, only for an HTTPS proxy of yours in front | Not allowed |
| `--trusted-proxy` | The address of that proxy, so that the page and the audit log know [who is behind it](../ACCESS.md#behind-a-proxy). It can be repeated | Everybody has the address of the proxy |
| `--data` | The folder with everything | `/var/lib/oxhive` |

Some services come turned off, because not everybody needs them. Each one is turned on in its chapter, the first two with a button of the page: [containers](18-containers.md),
[networks](41-networks-of-a-node.md), [LVM and ZFS](21-locations.md) and [folders of the node](17-folders-of-the-node.md).

## What goes wrong

While you install:

| You see | What to do |
|---|---|
| The computer starts its old system, or says that there is nothing to start from | Choose the USB drive with the key of the start. If it is not in the list, write it again, with another program or in another USB drive |
| The screen stays black after the menu | Start again, and choose the line of the simple graphics. If not, the one in text |
| There is no drive, or yours is missing | Look at its cable, and press F5. If it is behind a RAID card, make the volume first in the settings of the card. If the settings of the computer have the drives in a mode "RAID" or "RST", choose AHCI |
| "There is no network card that this system knows. Some need firmware that is not in this image" | That card does not serve. Put in another one: most of Intel, Broadcom and Realtek with a cable are known |
| The card says **No cable** | The cable, the other end of it, or it is another card |
| A drive cannot be chosen, because of its sectors of 4096 bytes | The computer starts with BIOS, which cannot start from that drive. Choose UEFI in its settings |
| "It could not be installed" | It says why. The whole story is in `/run/oxhive-install.log`: when you close the message there is a terminal, where `less` shows it. If it says that the drive did not keep what was written, change the drive |

And afterwards:

| You see | What to do |
|---|---|
| The screen of the node says that it has no address | The cable, or the network does not give addresses. The address is in `/etc/systemd/network/10-oxhive.network`: correct it, and `systemctl restart systemd-networkd` |
| The browser says that it cannot connect | See that you wrote `https` and `:8443`, and that your computer is in the same network. In the node, `ss -ltn` has to show the port 8443 |
| A machine says that there is no virtualization, or `ls /dev/kvm` in the node says `No such file or directory` | It is off in the settings of the computer. Turn it on, as at the beginning of the chapter |
| "Too many attempts; wait a few minutes" | The password was wrong several times from your address. Wait |
| "Too many wrong passwords for this user" | Somebody is trying passwords for that name. Wait what it says, use a passkey, or enter from the browser of always |
| "stop Oxhive first: it is using this data folder" | The command of below was run with the service on. Stop it first |

**You lost the password of the page, or the phone and the recovery codes.** In a terminal of the node:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
systemctl start oxhive
```

It asks for the new password twice, and shows nothing while you write it. The machines go on meanwhile. Whoever can do this is `root` in the node, and so already owned everything in it.

## Try it

**1.** Restart the service while you have the page open. What happens to the page, and what would happen to a machine?

<details><summary>Answer</summary>

`systemctl restart oxhive`. The page says "No connection to Oxhive" and since when, and then asks you to log in again. A machine would go on running: it is
a program apart, and Oxhive finds it again when it comes back.

</details>

**2.** From another computer, open `http://192.0.2.10:8080`, with the address of your node. Why does it not work?

<details><summary>Answer</summary>

That door is only for the node itself, because it is not encrypted. It is not a fault, and it does not have to be corrected.

</details>

**3.** Somebody asks to enter by SSH with the password of `root`. What do you tell them?

<details><summary>Answer</summary>

That the node does not accept it, on purpose: passwords are guessed by programs that try day and night. They give you their public key, the file that ends in `.pub`, and you add it as a line of
`/root/.ssh/authorized_keys`. When they no longer have to enter, you delete that line, and nobody has to learn a new password.

</details>

## To know more

- [The first machine](02-first-machine.md) is the next chapter.
- [The image that installs a node](../ISO.md): what it does with the drive, what it checks, and what has been tried.
- [Hardening](55-hardening.md): what to close before others use it.

The image is based on Debian 13. Debian is a registered trademark of Software in the Public Interest, Inc. Oxhive is not affiliated with or endorsed by Debian. It has four packages of firmware for network and storage cards that are not
free software: [which ones, and why](../ISO.md).
