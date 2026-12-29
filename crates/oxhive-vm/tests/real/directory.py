#!/usr/bin/env python3
"""Logging in against real directories: OpenLDAP, and Samba as an Active Directory domain controller.

    cargo build -p oxhive-vm
    CI=true python3 crates/oxhive-vm/tests/real/directory.py target/debug/oxhive-vm

It installs packages and starts a domain controller with sudo, so it is only for a machine that is
thrown away afterwards, and refuses to run without CI=true. Everybody in it is made up. It takes about
25 minutes, almost all of it waiting for the times that docs/DIRECTORY.md declares; `--short` leaves
those out.
"""
import base64, hashlib, hmac, http.client, json, os, secrets, subprocess, sys, tempfile, time

if os.environ.get("CI") != "true":
    sys.exit("Only for a machine that is thrown away afterwards: it installs packages and a domain controller")

BIN, SHORT = os.path.abspath(sys.argv[1]), "--short" in sys.argv
ROOT = tempfile.mkdtemp(prefix="oxhive-directory-")
BEGAN, failures, started = time.time(), [], []
# As docs/DIRECTORY.md says.
LOOK, STALE = 300, 900


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, "" if good else detail)
    if not good:
        failures.append(what)


def case(what, f):
    """One that cannot be tried counts as failed, and the next ones go on."""
    try:
        return f()
    except (SystemExit, Exception) as e:
        check(what, False, e if isinstance(e, SystemExit) else repr(e))


def run(*cmd, **more):
    r = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **more)
    if r.returncode:
        # Without the arguments, which may have a password.
        raise SystemExit(f"{' '.join(cmd[:4])}... ended with {r.returncode}:\n{r.stdout[-3000:]}")
    return r.stdout


def sudo(*cmd, **more):
    return run("sudo", "-n", *cmd, **more)


def write(path, text):
    with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
        f.write(text)
    return path


def start(name, *cmd):
    log = open(f"{ROOT}/{name}.log", "w")
    p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
    started.append(p)
    return p


def stop(p):
    if p.poll() is None:
        # sudo passes it on to what it started.
        p.terminate() if os.stat(f"/proc/{p.pid}").st_uid == os.getuid() else sudo("kill", str(p.pid))
        p.wait(60)


def until(what, f, limit=90):
    end, last = time.time() + limit, None
    while time.time() < end:
        try:
            r = f()
            if r:
                return r
        except (OSError, SystemExit) as e:
            last = e
        time.sleep(1)
    raise SystemExit(f"never: {what}: {last}")


def password(more="ñ"):
    # A domain controller wants several kinds of characters.
    return f"Trial-{more}{secrets.token_hex(8)}"


def certificates():
    """An authority and a certificate for 127.0.0.1."""
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Trial authority", "-keyout", f"{ROOT}/ca.key", "-out", f"{ROOT}/ca.pem")
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=dc1.example.com", "-keyout", f"{ROOT}/server.key", "-out", f"{ROOT}/server.csr")
    ext = write(f"{ROOT}/ext", "subjectAltName=IP:127.0.0.1,DNS:dc1.example.com,DNS:login.example.com,DNS:oxhive.example.com\nextendedKeyUsage=serverAuth\n")
    run("openssl", "x509", "-req", "-days", "2", "-in", f"{ROOT}/server.csr", "-CA", f"{ROOT}/ca.pem", "-CAkey", f"{ROOT}/ca.key", "-CAcreateserial", "-extfile", ext, "-out", f"{ROOT}/server.pem")


def ldap(tool, url, dn, secret, text=None, *more):
    pw = write(f"{ROOT}/pw", secret)
    return run(tool, "-x", "-H", url, "-D", dn, "-y", pw, *more, input=text, env={**os.environ, "LDAPTLS_CACERT": f"{ROOT}/ca.pem"})


class Oxhive:
    def __init__(self, name, port, *more):
        self.port, self.config, self.logins = port, None, 0
        self.data, self.secret = f"{ROOT}/{name}", password()
        run(BIN, "--data", self.data, "passwd", input=self.secret + "\n")
        start(name, BIN, "--data", self.data, "serve", "--listen", f"127.0.0.1:{port}", "--accel", "tcg", *more)
        until(f"{name} answers", lambda: self.call("GET", "/login/directory")[0] == 200)
        self.admin = self.login("admin", self.secret, False)[2]

    def call(self, method, path, body=None, cookie="", source="127.0.0.1"):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30, source_address=(source, 0))
        try:
            c.request(method, f"/api{path}", None if body is None else json.dumps(body), {"content-type": "application/json", "x-oxhive": "1", "cookie": cookie or ""})
            r = c.getresponse()
            t, got = r.read().decode(errors="replace"), r.getheader("set-cookie")
        except http.client.HTTPException as e:
            raise OSError(repr(e))
        finally:
            c.close()
        return (r.status, json.loads(t) if t else None, got and got.split(";")[0]) if r.status < 300 else (r.status, t, None)

    def login(self, user, secret, directory=True):
        # Each one from another address: eight failures from the same one, and the next is not even asked.
        self.logins += 1
        return self.call("POST", "/login", {"user": user, "password": secret, "directory": directory}, source=f"127.0.1.{self.logins % 250 + 1}")

    def who(self, cookie):
        status, me, _ = self.call("GET", "/me", cookie=cookie)
        return (me["user"], me["access"]["role"]) if status == 200 else None

    def problem(self):
        return ((self.call("GET", "/directory", cookie=self.admin)[1] or {}).get("problem") or {}).get("text", "")

    def set(self, **change):
        self.config = {**(self.config or {}), **change}
        status, body, _ = self.call("PUT", "/directory", self.config, self.admin)
        if status != 204:
            raise SystemExit(f"the settings were not accepted: {status} {body}")

    def check(self, person="", **change):
        status, body, _ = self.call("POST", "/directory/check", {"settings": {**self.config, **change}, "person": person}, self.admin)
        if status != 200:
            raise SystemExit(f"the check did not run: {status} {body}")
        return body

    def comes_in(self, what, user, secret, expected):
        status, body, cookie = self.login(user, secret)
        got = self.who(cookie) if cookie else None
        check(what, got == expected, f"{status} {body} {got}; {self.problem()}")
        return cookie

    def stays_out(self, what, user, secret, expected=401):
        status, body, cookie = self.login(user, secret)
        check(what, status == expected and not cookie, f"{status} {body}")
        say("       it says to the administrators:", self.problem() or "nothing")


def rules(*list):
    return [{"group": g, "access": {"role": r, "vms": None}} for g, r in list]


def both(o, tls, starttls, pw):
    """What is the same with any directory."""
    def whole():
        v = o.check("ana")
        check("the check finds everything", all(s["state"] != "failed" for s in v["steps"]) and v["access"] and v["access"]["role"] == "operator", v)
        say("       groups of ana:", v["groups"])
    case("the check", whole)

    def refused(what, text, **change):
        v = o.check(**change)
        check(what, v["steps"][0]["state"] == "failed" and text in v["steps"][0]["text"], v)
    for what, text, change in (
        ("a certificate of an unknown authority is refused", "authority", dict(ca="")),
        ("the same with StartTLS", "authority", dict(servers=[starttls], ca="")),
        ("a certificate for another name is refused", "name", dict(servers=[tls.replace("127.0.0.1", "localhost")])),
        ("a wrong password of the account that reads is told", "does not accept the account", dict(secret=password())),
    ):
        case(what, lambda: refused(what, text, **change))
    o.set(servers=[starttls])
    o.comes_in("with StartTLS", "ana", pw["ana"], ("ana", "operator"))
    o.set(servers=[tls])
    o.stays_out("a wrong password", "ana", password())
    o.stays_out("an empty password", "ana", "")
    o.stays_out("the password of somebody else", "ana", pw["eve"])
    o.stays_out("somebody who does not exist", "nobody", pw["ana"])
    for typed in ("*", "an*", "ana)(objectClass=*"):
        o.stays_out(f"typing {typed}", typed, pw["ana"])
    case("a second factor that is required", lambda: required(o, pw))


def code(secret):
    """The one of an authenticator app at this moment."""
    of = hmac.new(base64.b32decode(secret), int(time.time() / 30).to_bytes(8, "big"), hashlib.sha1).digest()
    at = of[-1] & 15
    return f"{(int.from_bytes(of[at:at + 4], 'big') & 0x7FFFFFFF) % 1000000:06}"


def required(o, pw):
    """Somebody of the directory sets up an app here, and its code is asked for from then on."""
    def set_up(cookie, secret):
        status, begun, _ = o.call("POST", "/account/totp", {"password": secret}, cookie)
        assert status == 200, begun
        status, done, _ = o.call("PUT", "/account/totp", {"code": code(begun["secret"])}, cookie)
        assert status == 200, done
        return done["recovery"]
    ask = lambda who, proof: o.call("PUT", "/sign-in", {"second_factor": who, "idle_minutes": None, "longest_hours": 12, "proof": {"code": proof}}, o.admin)[0]
    mine = set_up(o.admin, o.secret)
    check("it can be required", ask("everybody", mine[0]) == 204)
    _, _, ana = o.login("ana", pw["ana"])
    check("somebody of the directory sees nothing before", o.call("GET", "/vms", cookie=ana)[0] == 403)
    hers = set_up(ana, "")
    check("and goes on with an app", o.call("GET", "/vms", cookie=ana)[0] == 200)
    status, body, cookie = o.login("ana", pw["ana"])
    check("the password of the directory is not enough then", not cookie and "second_factor" in body, f"{status} {body}")
    status, body, cookie = o.call("POST", "/login", {"user": "ana", "password": pw["ana"], "directory": True, "code": hers[0]})
    check("with the code it is", status == 200 and o.who(cookie), f"{status} {body}")
    # As it was, for the rest of the trial.
    check("it can be turned off", ask("nobody", mine[1]) == 204)
    check("an administrator takes hers away", o.call("DELETE", "/users/ana/totp", cookie=o.admin)[0] == 204)
    status, body, _ = o.call("DELETE", "/account/totp", {"password": o.secret, "code": mine[2]}, o.admin)
    assert status == 204, body


# ---- OpenLDAP ----

class OpenLdap:
    tls, starttls, base = "ldaps://127.0.0.1:1636", "ldap://127.0.0.1:1389", "dc=example,dc=com"

    def __init__(self):
        self.root, self.reader, self.pw = password(""), password(""), {n: password() for n in ("ana", "eve", "bo", "cho", "admin")}
        # Where its profile of AppArmor lets it read and write.
        etc, var = "/etc/ldap/trial", "/var/lib/ldap/trial"
        conf = write(f"{ROOT}/slapd.conf", "\n".join([
            *(f"include /etc/ldap/schema/{s}.schema" for s in ("core", "cosine", "nis", "inetorgperson")),
            "modulepath /usr/lib/ldap", "moduleload back_mdb", "moduleload ppolicy", "pidfile /run/slapd/trial.pid",
            f"TLSCACertificateFile {etc}/ca.pem", f"TLSCertificateFile {etc}/server.pem", f"TLSCertificateKeyFile {etc}/server.key",
            "security simple_bind=128", "database mdb", f'suffix "{self.base}"', f'rootdn "cn=root,{self.base}"', f'rootpw "{self.root}"', f"directory {var}",
            "overlay ppolicy", "ppolicy_hash_cleartext",
            "access to attrs=userPassword by anonymous auth by * none",
            f'access to * by dn.exact="cn=reader,{self.base}" read by anonymous auth by * none', ""]))
        sudo("mkdir", "-p", etc, var, "/run/slapd")
        sudo("cp", conf, f"{ROOT}/ca.pem", f"{ROOT}/server.pem", f"{ROOT}/server.key", etc)
        self.server = start("slapd", "sudo", "-n", "slapd", "-f", f"{etc}/slapd.conf", "-h", f"{self.starttls} {self.tls}", "-d", "0")
        until("OpenLDAP answers", lambda: self.admin("ldapwhoami") or True)
        person = lambda n: f"dn: uid={n},ou=staff,{self.base}\nobjectClass: inetOrgPerson\ncn: {n}\nsn: {n}\nuserPassword:: {base64.b64encode(self.pw[n].encode()).decode()}\nuid: {n}\n"
        group = lambda n, who: f"dn: cn={n},ou=groups,{self.base}\nobjectClass: groupOfNames\ncn: {n}\nmember: uid={who},ou=staff,{self.base}\n"
        self.admin("ldapadd", "\n".join([
            f"dn: {self.base}\nobjectClass: dcObject\nobjectClass: organization\ndc: example\no: Example\n",
            *(f"dn: ou={ou},{self.base}\nobjectClass: organizationalUnit\nou: {ou}\n" for ou in ("staff", "groups")),
            f"dn: cn=reader,{self.base}\nobjectClass: organizationalRole\ncn: reader\nobjectClass: simpleSecurityObject\nuserPassword: {self.reader}\n",
            *(person(n) for n in self.pw), group("ops", "ana"), group("others", "bo"), group("chiefs", "admin"),
            f"dn: cn=staff,ou=groups,{self.base}\nobjectClass: posixGroup\ncn: staff\ngidNumber: 2000\nmemberUid: eve\nmemberUid: cho\n"]))

    def admin(self, tool, text=None, *more):
        return ldap(tool, self.tls, f"cn=root,{self.base}", self.root, text, *more)

    def settings(self):
        g = lambda n: f"cn={n},ou=groups,{self.base}"
        with open(f"{ROOT}/ca.pem") as ca:
            return dict(enabled=True, name="OpenLDAP", kind="other", servers=[self.tls], account=f"cn=reader,{self.base}", secret=self.reader, base=f"ou=staff,{self.base}", groups_base=f"ou=groups,{self.base}",
                        login="uid", id="entryUUID", filter="", rules=rules((g("chiefs"), "administrator"), (g("ops"), "operator"), (g("staff"), "viewer")), session_hours=12, ca=ca.read())


def openldap():
    say("---- OpenLDAP ----")
    d, o = OpenLdap(), Oxhive("oxhive-openldap", 18160)
    say(run("dpkg-query", "-W", "slapd").strip())
    o.set(**d.settings())
    both(o, d.tls, d.starttls, d.pw)
    s = {"ana": o.comes_in("by a groupOfNames", "ana", d.pw["ana"], ("ana", "operator")), "eve": o.comes_in("by a posixGroup", "eve", d.pw["eve"], ("eve", "viewer")),
         "cho": o.comes_in("another one of that group", "cho", d.pw["cho"], ("cho", "viewer")), "admin": o.comes_in("with the name of somebody of here", "admin", d.pw["admin"], ("admin-2", "administrator"))}
    o.stays_out("without a rule", "bo", d.pw["bo"], 403)

    def leave():
        # Another group; closed by an administrator; removed.
        d.admin("ldapmodify", f"dn: cn=staff,ou=groups,{d.base}\nchangetype: modify\nadd: memberUid\nmemberUid: ana\n\ndn: cn=ops,ou=groups,{d.base}\nchangetype: modify\nreplace: member\nmember: cn=reader,{d.base}\n"
                f"\ndn: uid=eve,ou=staff,{d.base}\nchangetype: modify\nadd: pwdAccountLockedTime\npwdAccountLockedTime: 000001010000Z\n\ndn: uid=cho,ou=staff,{d.base}\nchangetype: delete\n")
        o.stays_out("closed there", "eve", d.pw["eve"])
        return [("OpenLDAP, another group", lambda: o.who(s["ana"]) == ("ana", "viewer")), ("OpenLDAP, closed", lambda: s["eve"] and not o.who(s["eve"])), ("OpenLDAP, removed", lambda: s["cho"] and not o.who(s["cho"]))]

    def silence():
        stop(d.server)
        o.stays_out("the directory is stopped", "ana", d.pw["ana"], 503)
        check("the open session goes on for now", o.who(s["ana"]) and o.who(s["admin"]))
        check("the administrator with a password here comes in", o.login("admin", o.secret, False)[0] == 200)
        # Counted from the last good answer, which was before it stopped.
        began = time.time()
        while time.time() < began + STALE + 5 and (o.who(s["ana"]) or o.who(s["admin"])):
            time.sleep(5)
        took = time.time() - began
        check(f"without an answer the sessions end within {STALE} s", not o.who(s["ana"]) and not o.who(s["admin"]) and took >= STALE - LOOK - 30, f"{took:.0f} s")
        say(f"       it took {took:.0f} s since it stopped; {o.problem()}")
    return leave, silence


# ---- Samba as a domain controller ----

class Domain:
    tls, starttls, base = "ldaps://127.0.0.1:636", "ldap://127.0.0.1:389", "DC=ad,DC=example,DC=com"

    def __init__(self):
        self.root, self.pw = password(""), {n: password() for n in ("reader", "ana", "eve", "bo", "cho", "dan", "fay")}
        ad = f"{ROOT}/ad"
        self.conf = f"{ad}/etc/smb.conf"
        sudo("rm", "-f", "/etc/samba/smb.conf")
        sudo("samba-tool", "domain", "provision", "--realm=AD.EXAMPLE.COM", "--domain=EXAMPLE", "--server-role=dc", "--host-name=dc1", "--host-ip=127.0.0.1", "--dns-backend=SAMBA_INTERNAL", f"--adminpass={self.root}", f"--targetdir={ad}")
        more = ["interfaces = lo", "bind interfaces only = yes", "server services = -dns, -dnsupdate, -nbt, -s3fs", "tls enabled = yes", f"tls keyfile = {ad}/server.key", f"tls certfile = {ad}/server.pem", f"tls cafile = {ad}/ca.pem"]
        sudo("sed", "-i", r"/^\[global\]/a " + r"\n".join(more), self.conf)
        sudo("mkdir", "-p", "/run/samba")
        # The key has to be of root and closed, or it does not start.
        for f in ("server.key", "server.pem", "ca.pem"):
            sudo("install", "-m", "600", f"{ROOT}/{f}", f"{ad}/{f}")
        self.server = start("samba", "sudo", "-n", "samba", "--foreground", "--no-process-group", "--debug-stdout", "-s", self.conf)
        until("the domain controller answers", lambda: self.admin("ldapwhoami") or True)
        for n, pw in self.pw.items():
            case(f"make {n}", lambda: self.tool("user", "create", n, pw))
        for g, who in (("team", "ana"), ("ops", "team"), ("staff", "eve,cho,dan,fay")):
            case(f"make the group {g}", lambda: (self.tool("group", "add", g), self.tool("group", "addmembers", g, who)))
        case("disable cho", lambda: self.tool("user", "disable", "cho"))
        # Everything that has to be escaped, both in a filter and in a name. samba-tool puts the name as
        # it comes, and a comma breaks it.
        rdn = base64.b64encode(r"CN=Ana Núñez\, (1) #*".encode()).decode()
        case("give ana a difficult name", lambda: self.admin("ldapmodify", f"dn: CN=ana,CN=Users,{self.base}\nchangetype: modrdn\nnewrdn:: {rdn}\ndeleteoldrdn: 1\n"))

    def tool(self, *a):
        return sudo("samba-tool", *a, "-s", self.conf)

    def admin(self, tool, text=None, *more):
        return ldap(tool, self.tls, f"CN=Administrator,CN=Users,{self.base}", self.root, text, *more)

    def settings(self):
        g = lambda n: f"CN={n},CN=Users,{self.base}"
        with open(f"{ROOT}/ca.pem") as ca:
            return dict(enabled=True, name="Domain", kind="active", servers=[self.tls], account=g("reader"), secret=self.pw["reader"], base=self.base, groups_base="", login="sAMAccountName", id="", filter="",
                        rules=rules((g("ops"), "operator"), (g("staff"), "viewer"), (g("Domain Users"), "administrator")), session_hours=12, ca=ca.read())


def domain():
    say("---- Samba, as an Active Directory domain controller ----")
    d, o = Domain(), Oxhive("oxhive-domain", 18161)
    say(run("dpkg-query", "-W", "samba").strip())
    o.set(**d.settings())
    both(o, d.tls, d.starttls, d.pw)
    ana = None
    for typed in ("ana", "EXAMPLE\\ana", "ana@ad.example.com"):
        ana = o.comes_in(f"by a group inside another, as {typed}", typed, d.pw["ana"], ("ana", "operator")) or ana
    eve = o.comes_in("by a group", "eve", d.pw["eve"], ("eve", "viewer"))
    o.stays_out("only in the primary group, which does not count", "bo", d.pw["bo"], 403)

    def closed(who, word):
        o.stays_out(f"{word} there", who, d.pw[who])
        v = o.check(who)
        check(f"the check says {word}", word in json.dumps(v["steps"]), v)

    def expired():
        d.admin("ldapmodify", f"dn: CN=dan,CN=Users,{d.base}\nchangetype: modify\nreplace: accountExpires\naccountExpires: 133000000000000000\n")
        closed("dan", "expired")

    def renewal():
        d.tool("user", "setpassword", "fay", f"--newpassword={d.pw['fay']}", "--must-change-at-next-login")
        o.stays_out("has to change the password there first", "fay", d.pw["fay"])
    case("disabled there", lambda: closed("cho", "disabled"))
    case("expired there", expired)
    case("has to change the password there first", renewal)

    def leave():
        case("disable eve", lambda: d.tool("user", "disable", "eve"))
        case("change the groups", lambda: (d.tool("group", "removemembers", "ops", "team"), d.tool("group", "addmembers", "staff", "team")))
        return [("domain, disabled", lambda: eve and not o.who(eve)), ("domain, another group outside of theirs", lambda: o.who(ana) == ("ana", "viewer"))]

    def silence():
        # The number of the person counts, not the name.
        d.admin("ldapmodify", rename(d))
        o.comes_in("with another name to log in, the same person", "anna", d.pw["ana"], ("ana", "viewer"))
    return leave, silence


def rename(d):
    """The change of the name to log in of ana, whatever way her distinguished name is written."""
    out = d.admin("ldapsearch", None, "-LLL", "-o", "ldif-wrap=no", "-b", d.base, "(sAMAccountName=ana)", "sAMAccountName")
    dn = next(l for l in out.splitlines() if l.startswith("dn:"))
    return f"{dn}\nchangetype: modify\nreplace: sAMAccountName\nsAMAccountName: anna\n"


def install():
    sudo("apt-get", "update")
    env = "DEBIAN_FRONTEND=noninteractive"
    sudo("env", env, "apt-get", "install", "-y", "--no-install-recommends", "slapd", "ldap-utils", "samba", "openssl", "qemu-system-x86", "qemu-utils")
    if subprocess.run(["apt-cache", "show", "samba-ad-dc"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
        sudo("env", env, "apt-get", "install", "-y", "--no-install-recommends", "samba-ad-dc", "samba-ad-provision")
    # The ones that the packages start: here each one has its own.
    for s in ("slapd", "smbd", "nmbd", "winbind", "samba-ad-dc"):
        subprocess.run(["sudo", "-n", "systemctl", "stop", s], stderr=subprocess.DEVNULL)
    certificates()


def main():
    install()
    parts = []
    for part in (openldap, domain):
        parts.append(case(part.__name__, part))
    parts = [p for p in parts if p]
    waiting = [w for leave, _ in parts for w in case("leaving", leave) or []]
    if SHORT:
        say("Without the waits: who leaves and what happens in silence were not tried")
    else:
        say(f"Waiting for what changed there, at most {LOOK} s")
        began = time.time()
        while waiting and time.time() < began + LOOK + 30:
            for w in [w for w in waiting if w[1]()]:
                check(f"{w[0]}, seen after {time.time() - began:.0f} s", True)
                waiting.remove(w)
            time.sleep(2)
        for w in waiting:
            check(f"{w[0]}, within {LOOK} s", False)
        # The domain first: it does not wait.
        for _, silence in reversed(parts):
            case("the end", silence)


def trial(main):
    """Runs it, stops what it started, and ends the program."""
    try:
        main()
    except SystemExit as e:
        check("to the end", False, e)
    finally:
        for p in reversed(started):
            try:
                stop(p)
            except (SystemExit, OSError, subprocess.TimeoutExpired) as e:
                say("could not stop", p.args[0], e)
        if failures:
            for f in sorted(os.listdir(ROOT)):
                if f.endswith(".log"):
                    print(f"==== {f}\n" + open(f"{ROOT}/{f}", errors="replace").read()[-4000:])
        subprocess.run(["sudo", "-n", "rm", "-rf", ROOT, "/etc/ldap/trial", "/var/lib/ldap/trial"])
    say("FAILED: " + "; ".join(failures) if failures else "Everything good")
    sys.exit(bool(failures))


if __name__ == "__main__":
    trial(main)
