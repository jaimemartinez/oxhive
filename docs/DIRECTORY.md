# LDAP and Active Directory

People log in with the password they already have in the directory of the company. Oxhive asks the
directory whether it is good, reads their groups, and the rules of *Users*, *Directory* say what they get.
The questions are in `crates/oxhive-vm/src/directory.rs`; what an answer is worth here is decided in
`crates/oxhive-vm/src/auth/company.rs`, by the same functions as the
[company account](../README.md#company-accounts).

If there is a provider of OpenID Connect in front of the directory, it is better to use that one: Oxhive
never sees the password, and the provider can ask for a second factor.

## Setting it up

1. Create an account in the directory that can only read people and groups. With Active Directory it has
   to be able to read `userAccountControl`, or nobody comes in.
2. Enter the servers, that account, and where people and groups are. *Check* tries each server by
   itself and says what is wrong.
3. *Check* with the name of a person, without their password, lists their groups, with a button
   to make a rule for each. The first rule that matches counts; without one there is no access.

## Logging in

- **The person chooses the directory** on the login page. A password of Oxhive is never sent to the
  directory, and one of the directory is never compared with those of here.
- **Always encrypted**, with `ldaps://` or with StartTLS on `ldap://`, and with the certificate checked, also
  when the server is on this computer. The authority of the company can be added.
- **What is typed is never part of the question**: it is escaped, and two people with the same name are
  nobody. An empty password is refused here, because many servers say yes to it.
- **A referral to another server is not followed.**
- **The password of a person is not kept**, neither in a file nor in the log. That of the account that
  reads is in `directory.json`, which only the user of the service can read, and it is not shown again. It has to be typed again
  if the servers, the account or the authority change, so that nobody can send it somewhere else.
- **Guessing** counts like with the passwords of here, before asking, so it stops soon. Each try
  also reaches the directory, which may lock the account by its own rules.
- **Up to 4 servers**, in order. The next one is used only if one does not answer: a refused password is not
  tried again elsewhere, since that would count as another try.

## Who is who

A person is the number that the directory never gives to somebody else: `objectGUID` with Active Directory,
`entryUUID` or the attribute you choose with the others. A new person with the name of one who left is
another user. If a user of here already has the name, the new one gets another, such as `ana-2`.

These users have no password nor API tokens here. **At least one administrator always keeps
a password of Oxhive**, so a failure of the directory never locks everybody out.

## Who leaves

| What happens in the directory | What happens here |
| --- | --- |
| Removed, disabled, or without a group that has a rule | The sessions end the next time it is asked, every 5 minutes |
| Moved to another group | The new access counts from the next time, without logging in again |
| It does not answer | Nothing for 15 minutes since the last good answer. Then the sessions end |

To put somebody out at once, disable the user here: that wins over any group. Changing the settings ends
the sessions that came through the directory, except that of whoever changes them.

## What it does not do

- It has no second factor of its own. If the [sign-in rules](ACCESS.md#the-rules) require one, its accounts set up an app here at their next
  sign-in, and the code is asked for after the password. An administrator removes the one of whoever lost it.
- Changing the password in the directory does not end the open sessions; disabling the account does.
- Groups inside groups count only with Active Directory. Its primary group (usually *Domain Users*) does not
  count, because it does not list its members.
- Changing where people are makes everybody a new user, since that is part of who they are.
- Whoever comes both by the company account and by the directory is two users.

## A strange answer

The library that speaks LDAP, `ldap3` 0.12.1, stops with a panic if a message has another shape than the
standard says, instead of giving an error. Only the server of the directory can send one, after its
certificate was accepted. Each question is wrapped so that the panic becomes an error: nobody comes in,
the open sessions go on until their 15 minutes, the administrators see that it does not answer like an LDAP
server, and the rest of Oxhive goes on. The panic leaves a line in the log of the service.

## What was tried

It has been tried with a small server made for the tests, which also answers like Active Directory, sends
garbage and stops answering.

With a real OpenLDAP 2.6.10 and with Samba 4.19.5 as an Active Directory domain controller, the ones of Ubuntu 24.04:

- in both, `ldaps://` and StartTLS, certificates of an unknown authority or for another name, wrong and empty passwords, and
  names made to change the search;
- in both, a second factor that is required: the person sets up an app at the login, and its code is asked for from then on;
- in OpenLDAP, groups of both kinds, somebody without a rule, and an account closed there;
- in Samba, a group inside another one, the three ways to type the name (`ana`, `EXAMPLE\ana`, `ana@ad.example.com`), the
  primary group, which does not count, and accounts that are disabled, expired or have to change the password first.

Whoever changed group, was closed or was removed in OpenLDAP lost what they had 286 seconds after it; whoever was disabled or
changed group in Samba, after 296. With OpenLDAP stopped, the open sessions ended within the 900 seconds, and the
administrator with a password here went on getting in.

The page has been tried with both in a real Chrome: setting it up, its check, a rule, a wrong password, the right one,
and beside them a user of here with a password and a passkey. No password was found in the logs, nor in the
data folder except the one of the account that reads the directory, which Oxhive needs.

No domain controller with Windows Server has been tried.
`crates/oxhive-vm/tests/real/directory.py` tries both on a computer that is thrown away afterwards.
