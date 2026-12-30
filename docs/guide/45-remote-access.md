# Remote access

[Español](es/45-remote-access.md)

At the end of this chapter you and the people of your company will reach your machines from home or from the street, with a phone or a laptop, without opening the machines to the Internet. You need
[a network](41-networks-of-a-node.md) of a node with a machine on it, and [a user](50-people-and-roles.md) for each person.

## The idea

The old way of entering from outside is to open a port in the router for each thing. All the Internet can then knock on it. The other way is a **VPN**: an encrypted tunnel from the device of the person to the network.

In most VPNs, whoever is inside reaches everything. Here each device reaches **the machines that its owner may use, and nothing else**.

![The laptop of Marta reaches web-1 through the tunnel, and does not reach db-1 nor the node](img/45-door.svg)

The permission is the one that the person already has in Oxhive. There is no second list to keep. If you take a machine away from somebody, their laptop stops reaching it, although it was in the middle of something.

The program of the device is **WireGuard**, which is free, and exists for iPhone, Android, Windows, macOS and Linux.

## A real case: Marta works from home

Marta looks after the page of the shop, web-1. She has nothing to do with the database, db-1. Both are on the network `inside`.

### 1. Turn it on

1. In **Users**, open **Remote access**, and press **Turn on…**.
2. In **Name or address from outside** write how your node is found from the Internet, for example `office.example.com`. Without a port.
3. Leave **Port** at 14794, and **Addresses of the devices** as they are. Press **Turn on**.

If there is a router in front of the node, send its **UDP** port 14794 to the node. It is usually called "port forwarding". It is the only port that has to be opened. To whoever does not have a key of yours, WireGuard does not answer at all.

> **Careful.** The name and the port are written in each device. If you change them, all the devices have to be added again. Choose a name that will last, and not an address that your provider may change.

### 2. Open the network

Until you open a network, the devices reach nothing.

1. In **Networks**, open the menu of `inside`, and choose **Edit…**.
2. In **Devices of people** choose **Reach it by remote access**. Press **Continue** and **Apply**.

![The dialog of the network inside, with its addresses, and the devices of people reaching it by remote access](img/45-inside.png)

One of the steps says "Create oxr-inside, where remote access comes in". It is the door of the drawing, and it takes an address near the end of the block, `10.10.0.252` in ours. The machines see that address as the one that calls them, and not the one of the laptop.

### 3. Give Marta her machine

She is a user with the role viewer over web-1 only. That is enough: the permission is called "Connect to machines from their own phone or laptop, over the VPN", and viewers have it. [People and roles](50-people-and-roles.md) says how to give it apart.

### 4. Marta adds her laptop

This is done by each person in their account, not by the administrator:

1. In **My account**, look for **Remote access**, and press **Add device…**.
2. Write a name, for example `Laptop`, the password, and the code of the second factor if you have one.
3. Install WireGuard. On a laptop press **Save the file**, and import it as a tunnel. On a phone, point the camera at the QR code.
4. Turn on the tunnel in WireGuard.

> **Careful.** That code and that file let in whoever has them, as you. They are shown once. Delete the file when it is imported, and do not send it by email.

The key is made by the browser. The node only gets the half that is public, so stealing the data of the node does not give anybody the way in.

### 5. Try it

From her laptop, which is in another network:

```sh
curl http://10.10.0.128
```

```text
The shop has 12 orders
```

And what she should not reach, which is the database, and the node itself:

```sh
curl -m 5 telnet://10.10.0.129:5432
curl -m 5 http://10.10.0.254:8080
nc -vz -w 3 10.10.0.252 22
```

```text
curl: (28) Connection timed out after 5002 milliseconds
curl: (28) Connection timed out after 5002 milliseconds
nc: connect to 10.10.0.252 port 22 (tcp) timed out: Operation now in progress
```

## What it reaches, exactly

- **All the ports of the machine.** The rules of [the firewall](43-firewall.md) are between machines, and do not count for the devices. The permission is over the machine, and not over one of its services. If Marta should only see the page and not try SSH, put a password or a key on SSH, which you
  should do anyway.
- **Not the page of Oxhive, nor the SSH of the node.** It must not be your only way in: if the network failed, you would be left outside.
- **Not the devices of others.** Neither do they reach yours.
- **The rest goes as always.** When Marta watches a film at home, it does not go through your office.
- **By the address, not by the name.** The page of her account says which one each machine has.

## Take it away

This is what is worth more than the way in. We left a `ping` going from the laptop of Marta, and took web-1 away from her in **Users**. In a little more than three seconds it stopped arriving. We gave it back, and in two it arrived again. She did nothing.

| What you do | What happens to her devices |
|---|---|
| You take away a machine, a group or a label | That machine is cut, in 5 seconds at most |
| You disable the user, or delete it | They are cut at once, and removed |
| You take away their second factor, or the password changes | The same. Whoever knew the old one may have added a device |
| You press **Cut…** beside a device | It is out at once. Its owner can add it again |
| The person does not enter the page for 30 days | They wait until the person enters |
| The company directory says that they left | They are cut at the next look, every 5 minutes |
| They sign in with an OpenID account | That service cannot be asked, so they wait after 7 days. To cut somebody before, disable the user here |

The devices of everybody are in **Users**, **Remote access**, with the last time that each one connected:

![The section of remote access in Users: it is on, the network inside is open, and marta has a laptop connected and a phone that is not](img/45-devices.png)

So when somebody loses a phone: **Remove…** it in **My account**, or **Cut…** it in **Users**. When somebody leaves the company: disable the user. [Company accounts](52-company-accounts.md) has the whole list for that day.

## Every setting

| Setting | What it is for | Keep in mind |
|---|---|---|
| **Name or address from outside** | Where the devices call | Without the port. Written in each device |
| **Port** | UDP, 14794 | From 1024 to 65535. Written in each device |
| **Addresses of the devices** | A private block for them | It should not be in use here, nor where people connect from. Between /16 and /28 |
| **Turn off…** | Nobody enters | The devices are kept, for when you turn it on again |
| **Devices of people**, in a network | Whether they reach that network | Only in networks of one node, by IPv4 |

In the list **Devices** there is whose each one is, its state, when it last connected, and what it has downloaded and sent. "Machines that no device reaches" gives the reason beside each one.

In **My account**, **I have my own key** is for whoever makes the key on the device: write only the public one. The file that you save then lacks the private key, and you have to write it in.

| Route | What it does |
|---|---|
| `GET /vpn` | The settings and the devices of everybody |
| `PUT /vpn/settings` | Turn it on or off, and change it |
| `DELETE /vpn/{user}/{device}` | Cut a device |
| `GET`, `POST /account/devices` | Your devices, and add one |
| `DELETE /account/devices/{device}` | Remove one of yours |

All of them are only for the browser. A [token](72-automation.md) cannot open a way in.

Each device that is added or cut, and each change of the settings, is in [the audit](54-audit.md): "marta added the device Laptop for remote access".

## What goes wrong

| What you see | What it means | What to do |
|---|---|---|
| Write the name or the address by which the devices find this node from outside, without the port | There was a port, or a character that does not go there | Only the name |
| The port has to be between 1024 and 65535 | | Leave 14794 |
| The addresses of the devices have to be a private block between /16 and /28, like 10.213.0.0/20 | It was a public block, or of another size | Leave the one that there was |
| No network is open to the devices, so they reach nothing. Edit a network and open it. | Step 2 is missing | Open the network |
| None of your machines can be reached yet: an administrator has to open its network. | The same, seen by the person | |
| There is no machine that you may reach like this: an administrator has to give you access to one. | The person has no machine | Give them one |
| It was added before office was open: to reach it, remove it and add it again | The device has written in it only the networks that there were | Do that |
| WireGuard says that it is active, and nothing arrives | WireGuard never says that nobody answers. Look at whether it has received something: if it is 0, it does not reach the node | Is the UDP port of the router open? Is the name right? |
| It works with the phone's data, and not at a friend's house | That house uses the same addresses as your network | Choose blocks that few use from the beginning, for example `10.87.40.0/24`, and not the one that every router of a house brings |
| It stopped when Docker was installed on the node | Docker leaves a firewall that drops what goes from one network to another | Do not put Docker on the node. Put it in a machine |
| It stopped when the machine was moved to another node | The door is of one node | Turn on remote access there too, and add the device |

The last three are known limits. We did not provoke them for this chapter.

## Try it

**1.** Somebody asks you to open port 3389 of the router, to use the desktop of their Windows machine from home. What do you offer?

<details><summary>Answer</summary>

Remote access. The machine goes on a network that is open to the devices, and the person adds their laptop. Then they use the remote desktop with the inside address. Nobody else in the world sees that port.

</details>

**2.** Marta changes her password, and says that her phone "has broken".

<details><summary>Answer</summary>

It is on purpose. With the password, all her devices are removed, because whoever knew the old one could have added one. She has to add hers again.

</details>

**3.** May an external technician enter one machine for one week?

<details><summary>Answer</summary>

Yes. Make a user, viewer over that machine only, and let them add their device. After the week, disable the user. Write it in your calendar, because no setting does it by itself on a date.

The 30 days without entering the page do not do it for you. They are longer than the week, they begin again each time the technician enters, and afterwards entering is enough for the device to work again.

</details>

## To know more

- [How it is made, and why like this](../NETWORKS-ACCESS.md#remote-access).
- [Second factor and passkeys](53-second-factor-and-passkeys.md), which here matter more than ever: with the password and the second factor, one adds a device.
- [Hardening](55-hardening.md), with what else should be closed.
