#!/usr/bin/env python3
"""Signing in with the accounts of a company, pressed in the page: a real Keycloak as the provider of OpenID Connect,
OpenLDAP, and Samba as an Active Directory domain controller. The cases of the page are in company-page.mjs.

    cargo build -p oxhive-vm
    CI=true python3 crates/oxhive-vm/tests/real/company.py target/debug/oxhive-vm

Only for a machine that is thrown away afterwards, and it refuses to run without CI=true: it installs packages with
sudo, starts a domain controller and a container, and writes names in /etc/hosts and an authority where Chrome looks
for them. Everybody in it is made up, and their passwords are made in the moment. No password is ever written in a log:
the end of the trial looks for all of them in everything that was written.
"""
import json, os, secrets, ssl, subprocess, sys, urllib.error, urllib.parse, urllib.request

import directory as d
from directory import Domain, OpenLdap, Oxhive, case, check, password, run, say, start, sudo, until, write

HERE = os.path.dirname(os.path.abspath(__file__))
IMAGE = "quay.io/keycloak/keycloak:26.4"
LOGIN = "https://login.example.com:9443"
CONTAINER = "oxhive-trial-keycloak"


class Keycloak:
    """As in a company: over TLS, with its own authority, a realm, groups and one client."""

    def __init__(self):
        self.root, self.secret = password(""), secrets.token_urlsafe(32)
        self.pw = {n: password() for n in ("ana", "eve", "bo", "cho", "boss")}
        certs = f"{d.ROOT}/keycloak"
        os.mkdir(certs)
        # The user of the container is another one. The folder above is closed, and the key is worth two days.
        for f in ("server.pem", "server.key"):
            run("install", "-m", "644", f"{d.ROOT}/{f}", certs)
        env = write(f"{d.ROOT}/keycloak.env", f"KC_BOOTSTRAP_ADMIN_USERNAME=root\nKC_BOOTSTRAP_ADMIN_PASSWORD={self.root}\n")
        run("docker", "run", "-d", "--name", CONTAINER, "--network", "host", "--env-file", env, "-v", f"{certs}:/certs:ro", IMAGE, "start",
            f"--hostname={LOGIN}", "--https-port=9443", "--https-certificate-file=/certs/server.pem", "--https-certificate-key-file=/certs/server.key")
        self.tls = ssl.create_default_context(cafile=f"{d.ROOT}/ca.pem")
        until("Keycloak answers", self.token, 240)
        say("Keycloak", self.call("GET", "/admin/serverinfo")["systemInfo"]["version"])
        person = lambda n, **more: {"username": n, "enabled": True, "firstName": n, "lastName": "Example", "email": f"{n}@example.com", "emailVerified": True,
                                    "credentials": [{"type": "password", "value": self.pw[n], "temporary": False}], **more}
        self.call("POST", "/admin/realms", {"realm": "staff", "enabled": True, "groups": [{"name": n} for n in ("ops", "staff", "others")], "users": [
            person("ana", groups=["ops"]), person("eve", groups=["staff"]), person("bo", groups=["others"]), person("boss"),
            # The provider asks this one for its own second factor, and has them set it up the first time.
            person("cho", groups=["staff"], requiredActions=["CONFIGURE_TOTP"])]})
        self.call("POST", "/admin/realms/staff/clients", {"clientId": "oxhive", "secret": self.secret, "publicClient": False, "standardFlowEnabled": True, "directAccessGrantsEnabled": False,
            "redirectUris": ["https://oxhive.example.com:18443/api/login/company/callback"],
            "protocolMappers": [{"name": "groups", "protocol": "openid-connect", "protocolMapper": "oidc-group-membership-mapper",
                                 "config": {"claim.name": "groups", "full.path": "false", "id.token.claim": "true", "access.token.claim": "false", "userinfo.token.claim": "false"}}]})

    def send(self, method, path, body, headers):
        r = urllib.request.Request(LOGIN + path, body, headers, method=method)
        try:
            with urllib.request.urlopen(r, context=self.tls, timeout=30) as a:
                t = a.read()
                return json.loads(t) if t else None
        except urllib.error.HTTPError as e:
            # Its answer says what was wrong, and not what was sent.
            raise SystemExit(f"Keycloak: {method} {path}: {e.code} {e.read()[:300]}")

    def token(self):
        form = urllib.parse.urlencode({"grant_type": "password", "client_id": "admin-cli", "username": "root", "password": self.root}).encode()
        return self.send("POST", "/realms/master/protocol/openid-connect/token", form, {"content-type": "application/x-www-form-urlencoded"})["access_token"]

    def call(self, method, path, body=None):
        return self.send(method, path, None if body is None else json.dumps(body).encode(), {"content-type": "application/json", "authorization": f"Bearer {self.token()}"})


def oxhive(name, port, more):
    """Its page is at a name and with a certificate that the browser accepts, or there would be no passkeys."""
    o = Oxhive(name, port, "--https", f"127.0.0.1:{more}", "--https-cert", f"{d.ROOT}/server.pem", "--https-key", f"{d.ROOT}/server.key")
    return {"address": f"https://oxhive.example.com:{more}", "admin": o.secret}


def written(all_of_them):
    """Where a password ended up, of what the trial and the servers wrote. The two that Oxhive keeps to work are in files of their own."""
    found = []
    for folder, _, files in os.walk(d.ROOT):
        inside = folder.startswith(tuple(f"{d.ROOT}/oxhive-{n}" for n in ("company", "openldap", "domain")))
        for f in files if inside else [f for f in files if f.endswith(".log")]:
            try:
                with open(f"{folder}/{f}", "rb") as x:
                    text = x.read()
            except OSError:
                continue
            for who, pw in all_of_them:
                its_own = (who == "client" and f == "oidc.json") or (who == "reader" and f == "directory.json")
                if not its_own and any(w.encode() in text for w in (pw, json.dumps(pw)[1:-1], urllib.parse.quote(pw, safe=""))):
                    found.append(f"{who} in {os.path.relpath(f'{folder}/{f}', d.ROOT)}")
    return found


def main():
    d.install()
    sudo("apt-get", "install", "-y", "--no-install-recommends", "libnss3-tools")
    sudo("sh", "-c", "echo 127.0.0.1 login.example.com oxhive.example.com dc1.example.com >> /etc/hosts")
    nss = os.path.expanduser("~/.pki/nssdb")
    os.makedirs(nss, exist_ok=True)
    if not os.path.exists(f"{nss}/cert9.db"):
        run("certutil", "-d", f"sql:{nss}", "-N", "--empty-password")
    run("certutil", "-d", f"sql:{nss}", "-A", "-t", "C,,", "-n", "Trial authority", "-i", f"{d.ROOT}/ca.pem")

    keycloak, ldap, ad = Keycloak(), OpenLdap(), Domain()
    say(run("dpkg-query", "-W", "slapd", "samba").strip().replace("\n", ", "))
    with open(f"{d.ROOT}/ca.pem") as f:
        ca = f.read()
    # What the page writes in the settings, as a person copies it.
    fields = lambda s: {k: s[k] for k in ("name", "kind", "account", "secret", "base", "groups_base", "login")} | {"servers": s["servers"][0], "ca": ca}
    plan = {
        "company": oxhive("oxhive-company", 18162, 18443) | {"provider": LOGIN, "container": CONTAINER, "root": keycloak.root, "people": keycloak.pw,
            "settings": {"name": "Example Ltd", "issuer": f"{LOGIN}/realms/staff", "client_id": "oxhive", "client_secret": keycloak.secret, "ca": ca}},
        "directories": [oxhive("oxhive-openldap", 18163, 18444) | {"people": ldap.pw, "settings": fields(ldap.settings())},
                        oxhive("oxhive-domain", 18164, 18445) | {"people": ad.pw, "settings": fields(ad.settings())}],
    }
    file = write(f"{d.ROOT}/plan.json", json.dumps(plan))
    r = subprocess.run(["node", f"{HERE}/company-page.mjs", file], env={**os.environ, "NODE_EXTRA_CA_CERTS": f"{d.ROOT}/ca.pem"}, timeout=1500)
    check("the page", r.returncode == 0, f"ended with {r.returncode}")
    with open(f"{d.ROOT}/keycloak.log", "w") as f:
        subprocess.run(["docker", "logs", CONTAINER], stdout=f, stderr=f)
    everybody = [(f"{n} of the page", o["admin"]) for n, o in (("company", plan["company"]), *zip(("openldap", "domain"), plan["directories"]))]
    everybody += [(n, pw) for s in (keycloak, ldap, ad) for n, pw in s.pw.items()] + [("reader", ldap.reader), ("client", keycloak.secret), ("root of Keycloak", keycloak.root)]
    check("no password is written in a log nor kept", not (f := written(everybody)), ", ".join(f))


def whole():
    try:
        main()
    finally:
        subprocess.run(["docker", "rm", "-f", CONTAINER], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


if __name__ == "__main__":
    d.trial(whole)
