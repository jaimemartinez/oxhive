# Passkeys

A passkey is a key that a phone, a computer or a security key keeps, and that signs only for the name of
one server. A page that copies the one of Oxhive at another name gets nothing from it, unlike a password or a
code. They follow the WebAuthn standard. The checks are in `crates/oxhive-vm/src/passkeys.rs`, and what
they are worth in `src/auth/passkeys.rs`.

They are added in *My account*, up to 20 for each person, and are worth two things:

- **Alone**, in the place of the password and of the second factor, if the device checks who is there (a
  fingerprint, a face, a PIN). One that only asks to be touched does not let in alone.
- **After the password**, in the place of a code, for whoever has the second factor on. The second factor can
  be an authenticator app or the passkeys themselves. Turning it on gives recovery codes in both cases.

Adding a passkey does not make the password worth less: that is turned on apart, in *Second factor*, by using a
passkey in that moment, so nobody is left out by one that does not work.

## Where they work

Browsers use them only over HTTPS with a certificate that they accept, and at a name: not at an address like
192.0.2.1, nor after going past a warning about the certificate. On the same computer, `http://localhost:8080`
works too. Each passkey is for the name where it was added: with two names, add one at each. A proxy in front
has to pass on the `Host` that the browser asked for, and `X-Forwarded-Proto`.

An administrator can [require a second factor](ACCESS.md#the-rules) of everybody: whoever has none sets up a passkey or an app at their next sign-in.

Where they do not work, the page does not offer them, and whoever has them as second factor writes a recovery code.

## What does not get around them

- **Whoever knows only the password** does not leave a passkey behind if there is a second factor: adding
  a passkey or an authenticator asks for the password and for that factor.
- **Whoever added one knowing the password** loses it when the password changes: the page lists the passkeys, and only
  those left marked stay. With a password set by an administrator or with `oxhive-vm passwd`, none stays, and the second
  factor is still asked for.
- **What the browser signs is worth once**, for five minutes, for one person and for one thing: what is signed to
  enter does not add a passkey, nor the other way around. The server signs what it asks for instead of
  keeping it, so asking many times fills nothing.
- **A count that goes back** is refused: the device may have been copied. The passkeys that are shared among several
  devices do not count.
- **Users of the company account** have none here: they would get in after leaving the company. Who links a
  company account to a user with a password can use the passkey as the second factor after it.
- **The login page does not say who has passkeys.** Only whoever has given the right password is told.

The maker of the device is not asked for, so any that the browser accepts is good.

## The file

They are in `passkeys.json`, beside `users.json`, and only the public keys: whoever reads it cannot get in with it.
Each entry is tied to the password that the user had, so a change of password or another person with the
same name, made by a version that does not know this file, leaves them worth nothing.

If the file is damaged, Oxhive does not start: taking it as empty would let in with only the password whoever
asked for more. **An earlier version does not know it**: going back to one, whoever has only passkeys as second factor
gets in with the password alone until the next update.

## What was tried

It has been tried with a device made for the tests, and in a real Chrome with the simulated one that Chrome brings, alone,
after the password or the company account, and to set up a second factor that is required. Not yet with a real one, such as a security key or a phone.
