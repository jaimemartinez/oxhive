# Company accounts

[Español](es/52-company-accounts.md)

At the end of this chapter the people of your company enter Oxhive with the account that they already have, and whoever leaves the company stops entering. You need to know [how roles work](50-people-and-roles.md), and somebody who
administers the accounts of the company. If nobody does, because you are three, you do not need this chapter: make a user for each one.

## The idea

A company already has a list of its people. With a list apart in each program, somebody leaves and one of them is forgotten. That forgotten user is a way in that nobody watches. Oxhive can ask the list of the company instead of having its own.

There are two ways to ask, and they are not equal:

![With a provider the password goes only to the provider, and with a directory it passes through Oxhive](img/52-two-ways.svg)

| | **Company account** | **Directory** |
|---|---|---|
| What it speaks to | A provider of OpenID Connect: a page of the company where one signs in, for all the programs | LDAP or Active Directory: the list itself |
| Who sees the password | Only the provider | Oxhive, for the moment that it takes to ask. It does not keep it |
| Second factor | The one of the provider | None |
| When somebody leaves | At their next sign in. An open session lasts at most the hours that you choose | In 5 minutes at most |

**If you can choose, choose the provider.** If there is only a directory, that works too. A provider is often put in front of the directory, and then use the provider.

In both, **the groups decide**. The company says that Marta is in the group `shop`, and you say what `shop` may do here, with a **rule**. Nobody has to make a user for Marta: it is made the first time that she enters.

![Marta is in shop and staff, and the first rule that matches, the one of shop, gives her operator over two machines](img/52-rules.svg)

> **Careful.** Here things are not added, unlike in [roles](50-people-and-roles.md). Only the first rule that matches counts. Put first the one that gives more. In the menu of each rule are **Move up** and **Move down**.

## Before you begin

At least one administrator keeps a password of Oxhive, always. It cannot be avoided: Oxhive refuses the change that would leave none. That way, on the day that the provider does not work, somebody enters. Keep that password where two people can find it, and give that user [a second factor](53-second-factor-and-passkeys.md).

## A real case: the provider of the company

### 1. Register Oxhive at the provider

Whoever administers the provider makes there a **web application** (some call it client). It needs two things:

- **The redirect address**, where the provider sends the person back. Oxhive tells you which one: in **Users**, **Company account**, press **Set up…**, and under **Address of Oxhive** there is a line like this, to copy exactly:

  ```text
  https://oxhive.example.com:8443/api/login/company/callback
  ```

- **The groups in the ID token.** Many providers do not send them unless they are told to. It is the step that is most often missing. In Keycloak it is a mapper of the kind "Group Membership" in the client, with "Token Claim Name" `groups` and "Add to ID token" on. With "Full group path" off, the groups come with their plain name.

It gives you back a **client ID** and a **secret**.

### 2. Write it in Oxhive

In the same dialog:

1. In **Name**, what the button will say, for example `Example Ltd`.
2. In **Provider address**, the one that the provider calls "issuer", for example `https://login.example.com/realms/staff`.
3. **Client ID** and **Client secret**.
4. In **Claim with groups**, the name with which the groups come. It is usually `groups`.
5. Press **Save**.

### 3. Check

Press **Check**. It tries each piece by itself:

| Line | When it is good | When it is not |
|---|---|---|
| **Provider** | It answers, its certificate is good and it publishes its keys | It says what is wrong with the address or the certificate |
| **Clock** | It agrees with that of the provider | The clock of this server is 400 seconds behind that of the provider: valid proofs will be refused |
| | | **Not sure**: The provider does not say what time it has |
| **Client** | The provider has nothing against the client ID and its secret | The provider refuses: … |
| **Redirect address** | The provider accepts … | The provider refuses it. Add exactly this one to the client there: … |
| **Rules** | It does not appear | **Not sure**: There are none, so nobody new can get in |

Those two **Not sure** are normal. The one of **Rules** goes away with the first rule, which is the next step. The one of **Clock** stays if the provider does not send the time: ours, Keycloak 26.4, does not. Then look yourself that the clock of the node is right.

### 4. The rules

Press **New rule…**. In **Group** write the group exactly as the provider sends it. In Keycloak, with "Full group path" on, it comes with a slash: `/shop`. Then the role and the machines, as for [a user](50-people-and-roles.md). For the shop, we make first `shop` with **Operator** over web-1 and db-1, and then `staff` with
**Viewer** over web-1.

A person without a rule does not enter, and nothing is made for them.

### 5. Try it

Close your session, or open a private window. In the page to enter there is a new button, **Sign in with Example Ltd**. The user of Marta appears afterwards in **Users**, with "Company groups" in **Access from**.

She has no password here, so she cannot make API tokens: a program needs a user of its own. If you give one more thing to her, in **Roles…**, it is added to what the rule gives. Her **Access…** cannot be changed here, because the group decides it.

## A real case: Active Directory, or LDAP

1. In the directory, make an account that can only read people and groups. With Active Directory it has to be able to read `userAccountControl`, or nobody comes in.
2. In **Users**, **Directory**, press **Set up…**. In **Kind** choose **Active Directory** or **Another LDAP server**.
3. In **Servers** write one on each line, up to 4: `ldaps://dc1.example.com`. The next one is used only if one does not answer.
4. In **Account** and **Its password**, the ones of step 1.
5. In **People are in**, the part of the tree where they are: `ou=staff,dc=example,dc=com`. Press **Save**.
6. Press **Check…**, and in **Somebody** write the name of a person, **without** their password. It says which groups they are in and what they would get. Beside each group there is **New rule…**, so you do not have to write its long name.

In the page to enter, the person chooses in **Account of** the name of your directory. "This server" is for the users of here. It is chosen on purpose: that way a password of Oxhive is never sent to the directory.

Without encryption there is no connection. With `ldap://` it begins with StartTLS. If the certificate of the directory comes from an authority of the company, paste that certificate in **Own authority**.

## A person who already had a user

Ana had a user here before. If she enters with her company account, she would be another person, `ana-2`: **an equal name does not join two accounts**, and neither does an equal email. Anybody could have a provider give them that name.

So she says it herself. In **My account**, in **Company account**, she links it with her password of here and signs in at the provider. After that she enters with either of them, and keeps the access that she had here: the rules do not count for her. If her user here has [a second factor](53-second-factor-and-passkeys.md), she is asked for it after the provider, and a passkey is good for that. When she changes her password of here, the link is gone, and she makes it again.

This is only for the provider. A user of the directory cannot be linked to one of here.

## When somebody leaves

| What happens at the company | With the provider | With the directory |
|---|---|---|
| Their account is closed or removed | They cannot enter again. An open session goes on until it ends, 12 hours at most | The session ends at the next look, every 5 minutes |
| They change group | At their next sign in | In 5 minutes, without entering again |
| It does not answer | Nobody new enters. Nobody is put out because of it: the open sessions go on until they end | The open sessions go on for 15 minutes since the last good answer, and then end |

In our trial, a change of group or a closed account took up to 287 seconds to count here with OpenLDAP, and up to 297 with Samba as Active Directory. When we stopped the directory, the open sessions ended after 890 seconds, and the administrator with a password here still came in.

We also stopped the provider. The page to enter then says "Example Ltd is not available now. An administrator can see why in the settings of the company account". Whoever was in went on, and the administrator with a password here came in, with their second factor. When the provider came back, the company account worked again without touching anything.

For the day that somebody leaves in anger, five minutes are many. **Disable them here first**, in **Users**, and then at the company. Disabling wins over any group, and works at once. Do not delete them: with a rule that still matches, they would be made again.

> **Good to know.** If with the provider 12 hours are too many, choose less in **Sessions last**, from 1 to 12.

The whole list for that day:

1. **Disable…** in **Users**. Their sessions, tokens and devices of [remote access](45-remote-access.md) end.
2. Close the account at the company.
3. In the machines: their users, their SSH keys, and the passwords that they knew.
4. The password of the backups, if they had it.
5. Read [the audit log](54-audit.md) of their last days.

## With what it was tried

With whole programs and a real browser, Chrome 158:

- **Provider:** Keycloak 26.4.7. A person came in by their group, had another role after changing group there, and without a rule did not come in. An account disabled there did not come back in. The second factor of Keycloak worked, and after it that of Oxhive for a
  linked user. So did linking, and Keycloak changing the key with which it signs.
- **Directory:** OpenLDAP 2.6.10, and Samba 4.19.5 as the domain controller of an Active Directory. Setting them up in the page, **Check…**, a rule, and a good and a bad password.

Entra ID, Google, Okta and a Windows Server have not been tried. If yours is one of them, begin with **Check**, and let one person in before all the others.

## Every setting

### Company account

| Setting | What it is | Good to know |
|---|---|---|
| **Name** | What the button says | Up to 40 characters |
| **Provider address** | What the provider calls issuer | With `https://`, and without a slash at the end if the provider does not have it |
| **Client ID**, **Client secret** | What the provider gave you | The secret is not shown again. You write it again if you change the provider, the client ID or the authority |
| **Address of Oxhive** | How the browsers reach this server | Only at this address can one sign in with the company |
| **Claim with groups** | Where the groups come | One that says a name is refused, because in many providers people change their own name |
| **Scopes** | What is asked of the provider | `profile email`. Some need one more so as to send the groups |
| **Sessions last** | From 1 to 12 hours | Then one signs in again |
| **Signing in** | On or off | Off, nobody enters like this, and the settings stay |
| **Own authority** | The certificate of an authority of the company | Only if the provider does not have a public one |

**Remove…** takes it all away. The users that it made stay without a way in, and the linked ones keep their password.

### Directory

| Setting | What it is | Good to know |
|---|---|---|
| **Name** | What is chosen in **Account of** | |
| **Kind** | Active Directory, or another | It changes what identifies a person |
| **Servers** | Up to 4, in order | After a refused password the next one is not asked |
| **Account**, **Its password** | Who looks for people | With reading it has enough |
| **People are in**, **Groups are in** | Where they are in the tree | If you change where people are, everybody is a new user |
| **Name to log in** | The attribute with the name that people type | `sAMAccountName`, or `uid` |
| **Unique number** | What never changes nor is given to another | Only for the ones that are not Active Directory. `entryUUID` |
| **Only who matches** | An LDAP filter | For example `(employeeType=staff)` |
| **Sessions last**, **Logging in**, **Own authority** | The same as above | |

Two limits: groups inside groups count only with Active Directory, and its primary group (usually "Domain Users") does not count.

When you save, the sessions opened with the company or with the directory end, except yours.

### From a program

Only from the browser, by an administrator of everything: `GET`, `PUT` and `DELETE /oidc`, `POST /oidc/check`, `GET`, `PUT` and `DELETE /directory`, `POST /directory/check`, and `DELETE /users/{name}/company`. And by each person, for their own: `POST` and `DELETE /account/company`.

## What goes wrong

| What you see | What it means | What to do |
|---|---|---|
| Your company account has no access here. Ask an administrator. | It entered at the provider, and no rule matches | Does the provider send the groups? Is the name exactly the same? |
| That attempt to sign in is no longer valid. Try again. | It took too long, or began in another browser | Begin again |
| The provider did not let you in. | The provider said no | Ask whoever administers it |
| Signing in with the company account failed. An administrator can see why in Users, Company account. | The reason is in that page, in "Last failed sign-in" | Read it there |
| In **Check**, **Provider**: the certificate of login.example.com comes from an authority this server does not know. If it is that of your company, add its certificate | The company signs its own certificates | Paste the certificate of that authority in **Own authority** |
| That company account already belongs to another user of this server. | It is linked to another | Unlink it there |
| You are using another address: the company account only works at … | The page is open at another name | Enter by that address |
| To sign in with Example Ltd, open Oxhive at … | The same, before entering | The same |
| Your account of the directory has no access here. Ask an administrator | The password is good, and no rule matches | **Check…** with that name |
| The directory is not available now. An administrator can see why in Users, Directory | No server answers | Enter with the administrator that has a password here |
| Nobody there has that name, or the filter leaves them out | In **Check…** | Look at **People are in**, **Name to log in** and the filter |
| Enter the client secret again: it is only kept while the provider, the client ID and the authority stay the same | You changed one of the three | It is on purpose: that way nobody sends the secret to another place |
| Too many attempts; wait a few minutes | 8 bad ones in 5 minutes from an address | Wait. In a directory, each one also counts there, and may lock the account. A new Active Directory domain locks none, and Microsoft [recommends 10](https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-10/security/threat-protection/security-policy-settings/account-lockout-threshold): ask how many yours allows |

## Try it

**1.** The rules are `staff`, Viewer, and below it `admins`, Administrator. The head of systems is in both groups and complains that they only look. Why?

<details><summary>Answer</summary>

The first that matches is `staff`. Move `admins` up. Order the rules from the one that gives more to the one that gives less.

</details>

**2.** The provider does not work, and it is Saturday. How do you enter?

<details><summary>Answer</summary>

With the administrator that has a password here. The form is in the same page, above the button of the company. If nobody knows that password, somebody with a keyboard in the node can put another one: [Disasters](81-disasters.md).

</details>

**3.** Somebody who left on Monday is still in the list of **Users**. Is it a problem?

<details><summary>Answer</summary>

If their account at the company is closed, they cannot enter. But disable the user, so that a mistake there does not open the door here again. Their name in the list helps to read the audit log.

</details>

## To know more

- [LDAP and Active Directory](../DIRECTORY.md): how it asks, and what it was tried with.
- [Second factor and passkeys](53-second-factor-and-passkeys.md), for the users that have a password here.
- [Audit](54-audit.md): who came in, and who did not.
