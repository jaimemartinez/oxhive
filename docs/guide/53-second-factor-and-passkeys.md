# Second factor and passkeys

[Español](es/53-second-factor-and-passkeys.md)

At the end of this chapter a stolen password will not be enough to enter, and you will know what to do on the day that somebody loses their phone. You need to have [Oxhive installed](01-install.md) and your user in it. [Install it](01-install.md#the-second-factor)
turned on the second factor of the first administrator. Here are the reasons, the other way, and the bad days.

## The idea

Passwords are stolen in three usual ways. Somebody uses the same one in another place, and that place loses it. Somebody looks while it is written. Or somebody writes it in a **page that copies the real one**.

A **second factor** is something else that is asked for besides the password. In Oxhive there are two kinds:

- **A code of an app** on your phone, which changes every 30 seconds.
- **A passkey**: a key that a phone, a computer or a small security key keeps, and that it uses when you put your finger, show your face or write a PIN.

Both stop whoever has only the password. They are not equal with the false page:

![The false page passes on the password and the code, and with a passkey the browser gives it nothing](img/53-false-page.svg)

A person looks at a page and sees that it is the usual one. A browser looks at its name. That is why a passkey is worth more: it does not depend on you being attentive on a Friday afternoon.

| What the thief has | Password alone | Password and code | Passkey |
|---|---|---|---|
| Your password | Enters | Does not enter | It is of no use |
| You, writing in a false page | Enters | Enters | Does not enter |
| Your phone, locked | It is of no use | It is of no use | It is of no use |
| Your computer, open, with Oxhive open | Enters | Enters | Enters |

The last line has no solution here. Lock the screen when you stand up.

## Which one to choose

- **If you open Oxhive by its address**, such as `https://192.0.2.10:8443`, or the browser warns about the certificate, only the code works. Browsers do not use passkeys there. [Which certificate](01-install.md#which-certificate) says how to have a name and a good certificate.
- **If you have a name and a good certificate**, use passkeys, and add **two**, on different devices. For example the laptop and the phone.
- You can have both things. Then the password can be followed by either.

## The code of an app

[Install it](01-install.md#the-second-factor) has the steps: **My account**, **Turn on…** beside **Second factor**, the key in the app, and the code that it shows. Until a good code comes back, nothing changes. You have 10 minutes.

At the end there are **10 recovery codes**. Each one is good once, in place of the code. Print them, or keep them in your password manager. Not in the phone, because it is what you are going to lose.

When fewer than 3 are left, **My account** says it: "You are running out of recovery codes: turn the second factor off and on again to get new ones."

## A passkey

### Add it

1. Open Oxhive by its name. In **My account**, in **Passkeys**, press **Add passkey…**.
2. In **Name** write which device it is, for example `Work laptop`. Write your password, and the code if you have a second factor.
3. Press **Continue**. The browser asks how to keep it, and the device asks for your finger, your face or your PIN.

Repeat it with another device. The list says when each one was used for the last time. One that you do not know, or that nobody has used for a year, is removed.

### Enter with it

In the page to enter, press **Log in with a passkey**. There is no need for the name or the password: the device has already checked that it is you, so one step has the two factors. A security key that only asks to be touched does not know who touches it. That one alone does not let in, but it is good after the password.

### Ask for it always

Adding a passkey does not make your password worth less: with the password alone one can still enter. To close that:

1. In **Second factor**, press **Turn on…**, and in **With** choose **My passkeys**.
2. Oxhive asks for one at that moment. That way nobody is left out by one that does not work.
3. Keep the recovery codes.

From then on, after the password it asks for a passkey, or for a recovery code.

## Who has to have it

In this order: the administrators of everything, then whoever has [remote access](45-remote-access.md), then the rest. An administrator can delete every machine and also every backup.

In **Users**, the column **Second factor** says who does not have it.

### Require it

1. Turn on your own first. Without it, Oxhive does not let you ask others for one.
2. In **Users**, press **Sign-in rules…**. In **Second factor** choose **Required for administrators** or **Required for everybody**.
3. Write your code, and press **Save**.

Nobody is left outside. Whoever has none sees, the next time that they enter or in a few seconds if they are inside, "a second factor is required here". They set up a passkey or an app there, keep the recovery codes, and go on. Until then nothing else opens. Tell them the day before.

| Who | What happens |
|---|---|
| Whoever enters with [an account of the company](52-company-accounts.md) | Nothing here: it is the company that asks for it. Look at whether it does |
| Whoever enters with the directory | They set up an app here, and its code is asked for after the password |
| A program with a token | It goes on. A program has no phone |

An administrator, for this, is also whoever can change or delete one single machine.

## The bad days

### "I have lost the phone"

If it is **yours**, enter with a recovery code. Turn the second factor off, and on again with the new phone: the old codes and the old key are no longer good. If it had a passkey, remove it.

If it is **of somebody else**, and they have no codes, an administrator does it: in **Users**, in the menu of the person, **Turn off second factor…**, or **Remove second factor and passkeys…** if there are passkeys.

> **Careful.** "I have lost the phone, take it off for me" is also what a thief says. Call that person at the number that you already had, or see them. Never answer to the message where they ask for it.

And disable the device of [remote access](45-remote-access.md) of that phone.

### "I am the only administrator, and I have lost everything"

It takes the keyboard of the node, or SSH. Stop Oxhive, write another password, and turn off the second factor:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
systemctl start oxhive
```

It asks for the new password. If a second factor is required and you cannot set up another one, for example because the clock of the node is wrong, add `--drop-sign-in-rules`: it forgets those rules. The machines go on while Oxhive is stopped. This is not a hole: whoever is root on the node can already do everything. It is a reason to take care of [who enters the node](55-hardening.md).

### "Somebody knows my password"

Change it in **My account**. This ends your other sessions, revokes your API tokens and takes the remote access away from your devices. If you have passkeys, the page shows them, and only the ones that you leave marked stay. Read the names: whoever knew the password could have added one.

Then look at **Recent logins**, below, with the hour and the address of each one, and at [the audit log](54-audit.md).

## What Oxhive does by itself

- **It counts the failures.** After 8 in 5 minutes from one address: "Too many attempts; wait a few minutes".
- **It also counts them for each person**, from wherever they come. After 10, each new one has to wait: 30 seconds, a minute, two, up to an hour. The browser where you have entered before does not wait for what a stranger does, and neither do a passkey or a session that is open. Nobody can lock you out by failing on purpose.
- **Each code is good once.** Somebody who reads it over your shoulder cannot use it after you.
- **It does not say who has a passkey**, nor if a user exists: "Wrong user or password" is the answer to both.
- **It keeps no password.** It keeps a calculation that is slow on purpose, and of the passkeys only the public half. With those files nobody can enter.
- **A session ends after an hour without use, and after 12 hours in any case.** A page that is only open is not use. An upload or a download is, and an open console for 4 hours. The times are in **Sign-in rules…**; a node that was installed before they existed only has the 12 hours. On a computer that is not yours, do not wait for that: click your name, above at the right,
  and then **Log out**. It ends the session of that browser, and the ones that you have in others go on.

## Every setting

All of them are in **My account**:

| Button | What it does |
|---|---|
| **Change password…** | At least 10 characters. Ends the rest of your sessions, your tokens and your devices |
| **Turn on…**, beside **Second factor** | With an app or with your passkeys. Gives 10 recovery codes |
| **Turn off…** | Asks for the password and for the factor. The passkeys go on letting you in alone |
| **Add passkey…**, **Remove…** | Up to 20 for each person |

In **Users**, for others: **New password…**, **Turn off second factor…** and **Remove second factor and passkeys…**. A new password that you put takes away all their passkeys, and the code of the app goes on.

In **Users**, **Sign-in rules…**, for everybody:

| Setting | What it does | In a new node |
|---|---|---|
| **Second factor** | Each one decides, required for administrators, or required for everybody | Each one decides |
| **Ends without use** | From 5 minutes to 24 hours, or never | 1 hour |
| **Lasts at most** | From 1 to 24 hours. It is also for the sessions that are open now | 12 hours |

For the node: `passwd --user NAME`, with `--drop-second-factor` if the second factor also has to go, and `--drop-sign-in-rules` to go back to asking nothing more.

### From a program

A program does not have a finger. It uses [a token](50-people-and-roles.md#a-token-for-a-program), which does not ask for a second factor. Because of that, give each token only the role and the machines that it needs, and an end. All that is above is only done from the browser: the routes `/logout`, `/account/password`,
`/account/totp`, `/account/second-factor`, `/account/passkeys`, `/account/tokens` and `/account/sign-ins`, and `DELETE /users/{name}/totp`.

## What goes wrong

| What you see | What it means | What to do |
|---|---|---|
| Wrong code: check the clock of your device | The codes depend on the hour | Set the phone to the automatic hour. If everybody fails, look at the clock of the node: `timedatectl` |
| Start again: the time to confirm ran out | More than 10 minutes with the key on the screen | Begin again |
| Passkeys work only over HTTPS and at a name, not at an address like 192.0.2.1. | You entered by the address, or the certificate is not good | Enter by the name |
| Below a passkey: "Only at node-a.example.com" | It was added at another name | Add another one here |
| The passkey was not used: it was cancelled, the time ran out, or this device has none for this server | The browser does not say which of the three | Is it the device where you added it? |
| That device already has a passkey of yours for this server | | You do not need another one there |
| It is your second factor: turn that off first, or add another passkey | You were going to remove the last one | Add the new one first |
| Your passkeys are your second factor: keep one, or turn that off first | You changed the password and left none marked | Leave one marked |
| Too many attempts; wait a few minutes | | Wait 5 minutes |
| Too many wrong passwords for this user. Wait 4 minutes, use a passkey, or log in from a browser where you did it before | Somebody tries passwords for that name, from many places | Do one of the three. Then look at [the audit log](54-audit.md) |
| Turn on your own second factor first, in your account | You wanted to require one without having it | Turn it on in **My account** |
| A second factor is required here. To use another one, add it first | You wanted to turn it off | Add the new passkey. For another app, an administrator removes yours, and you set it up when you enter |
| You were logged out because nobody was using the page | | Enter again. The time is in **Sign-in rules…** |

## Try it

**1.** Marta uses the same password in Oxhive and in a shop, and the shop has just lost its list. She has the code of an app. Is there a hurry?

<details><summary>Answer</summary>

She has to change it today, but nobody has entered with it alone: the code was missing. Without a second factor, the answer would be to disable the user now and read the audit log.

</details>

**2.** You enter by `https://192.0.2.10:8443` and in **Passkeys** there is no button. What is missing?

<details><summary>Answer</summary>

A name, and a certificate that the browser accepts at that name. Browsers do not give passkeys to an address.

</details>

**3.** Do it now: how many recovery codes do you have left, and where are they?

<details><summary>Answer</summary>

**My account** says how many. If you have had to think where they are, turn the second factor off and on, and keep the new ones where you will find them.

</details>

## To know more

- [Passkeys](../PASSKEYS.md): what does not get around them, and the file where they are.
- [Company accounts](52-company-accounts.md), if your company already asks for a second factor.
- [Hardening](55-hardening.md), with what else should be closed.
