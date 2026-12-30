#!/usr/bin/env python3
"""Does what the chapters "Every day" and "Automation" of the guide say, and the commands of "From Proxmox and VMware" and the fourth of the "Exercises", with a real mail server, a real cron and a real Prometheus. The scripts
and the settings are read from the chapters, and the alerts are pressed in the page.

    sudo packaging/trial/everyday.py --throwaway

Only for a computer with Ubuntu 24.04 that is thrown away after, with Oxhive just installed from its package, Node 22 and Chrome. It installs a
mail server, makes users, trusts a certificate, and ends by force the machines that it starts itself."""
import glob, json, os, re, signal, socket, subprocess, sys, time, traceback, urllib.parse, urllib.request

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from installed import Api, check, failed, password, sh, wait

broke = []

GUIDE = os.path.join(HERE, "../../docs/guide")
WATCH = "/etc/oxhive/watch.toml"
HOME = "/home/ana"
NODE = "node.example.com"
WORD = "the word of the mail"
api = Api()


def do(command):
    r = subprocess.run(["bash", "-euc", command], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise SystemExit(f"{command}\n{r.stdout}")
    return r.stdout.strip()


def ana(command):
    """What a person writes in the terminal of their own user."""
    r = subprocess.run(["runuser", "-u", "ana", "--", "bash", "-c", f"cd; umask 077; export HOME={HOME} OXHIVE=https://{NODE}:8443\n{command}"],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    return r.returncode, r.stdout.strip()


def block(chapter, words):
    """The piece of the chapter that has this text in it, as whoever reads it would copy it."""
    (page,) = glob.glob(f"{GUIDE}/{chapter}-*.md")
    found = [m[1] for m in re.finditer(r"^ *```\w+\n(.*?)^ *```$", open(page).read(), re.S | re.M) if words in m[1]]
    if len(found) != 1:
        raise SystemExit(f"chapter {chapter} has {len(found)} pieces with {words!r}")
    lines = found[0].split("\n")
    edge = min(len(l) - len(l.lstrip()) for l in lines if l.strip())
    return "\n".join(l[edge:] for l in lines)


def write(path, text, owner="root:root", mode="644"):
    with open(path, "wb") as f:
        f.write(text if isinstance(text, bytes) else text.encode())
    do(f"chown {owner} {path}; chmod {mode} {path}")


def press(*what):
    """In the page, with a browser."""
    r = subprocess.run(["node", f"{HERE}/everyday.mjs", *what], env=os.environ | {"PASSWORD": password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    check(r.returncode == 0, "in the page:", *what, "" if r.returncode == 0 else "\n" + r.stdout)
    return r.stdout


# ---- The mail server: Postfix, and Dovecot to know who sends ----

def mail_server():
    do("""echo 'postfix postfix/main_mailer_type select Internet Site' | debconf-set-selections
        echo 'postfix postfix/mailname string example.com' | debconf-set-selections
        apt-get update -q
        DEBIAN_FRONTEND=noninteractive apt-get install -qy postfix dovecot-core jq cron prometheus openssl qemu-utils
        for u in ana admins; do id $u 2>/dev/null || useradd -m -s /bin/bash $u; done
        echo '127.0.0.1 smtp.example.com node.example.com' >>/etc/hosts
        mkdir -p /root/ca && cd /root/ca
        openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj '/CN=Trial authority' -keyout ca.key -out ca.pem 2>/dev/null
        openssl req -newkey rsa:2048 -nodes -subj /CN=smtp.example.com -keyout /etc/ssl/private/mail.key -out mail.csr 2>/dev/null
        printf 'subjectAltName=DNS:smtp.example.com\\nbasicConstraints=CA:false\\n' >ext
        openssl x509 -req -in mail.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 30 -extfile ext -out /etc/ssl/certs/mail.pem 2>/dev/null""")
    trust(True)
    write("/etc/dovecot/dovecot.conf", """protocols =
ssl = no
passdb {
  driver = passwd-file
  args = scheme=PLAIN username_format=%u /etc/dovecot/people
}
userdb {
  driver = static
  args = uid=nobody gid=nogroup home=/nonexistent
}
service auth {
  unix_listener /var/spool/postfix/private/auth {
    mode = 0660
    user = postfix
    group = postfix
  }
}
""")
    write("/etc/dovecot/people", f"oxhive@example.com:{{PLAIN}}{WORD}\nadmins@example.com:{{PLAIN}}{WORD}\n", "root:dovecot", "640")
    do("""postconf -e myhostname=smtp.example.com 'mydestination=example.com, localhost' inet_interfaces=all \\
            smtpd_tls_cert_file=/etc/ssl/certs/mail.pem smtpd_tls_key_file=/etc/ssl/private/mail.key smtpd_tls_received_header=yes \\
            smtpd_sasl_type=dovecot smtpd_sasl_path=private/auth smtpd_sasl_authenticated_header=yes \\
            'smtpd_relay_restrictions=permit_sasl_authenticated, reject'
        for p in smtps submission; do
            postconf -M "$p/inet=$p inet n - y - - smtpd"
            postconf -P "$p/inet/smtpd_sasl_auth_enable=yes" "$p/inet/smtpd_client_restrictions=permit_sasl_authenticated,reject"
        done
        postconf -P smtps/inet/smtpd_tls_wrappermode=yes submission/inet/smtpd_tls_security_level=encrypt
        systemctl restart dovecot postfix""")


def trust(yes):
    """Whether this computer trusts who signed the certificate of the mail server, as it does with a public one."""
    at = "/usr/local/share/ca-certificates/trial.crt"
    do(f"cp /root/ca/ca.pem {at}; update-ca-certificates" if yes else f"rm -f {at}; update-ca-certificates --fresh")


def box(who="admins"):
    """The messages of a mailbox, with the lines whole that were cut to be sent."""
    try:
        return [m for m in re.split(r"^From .*\n", open(f"/var/mail/{who}").read().replace("=\n", ""), flags=re.M) if m]
    except FileNotFoundError:
        return []


def arrives(what, *words, at="admins", seconds=150, since=0):
    got = wait(lambda: next((m for m in box(at)[since:] if all(w in m for w in words)), None), seconds)
    check(got, what, "" if got else [re.findall(r"^Subject: .*", m, re.M) for m in box(at)[since:]])
    return got or ""


# ---- Oxhive ----

def alerts():
    s, v = api.call("GET", "/alerts")
    return (v.get("data") or {}) if s == 200 and isinstance(v, dict) else {}


def enter():
    return wait(lambda: api.call("POST", "/login", {"user": "admin", "password": password()})[0] == 200)


def restart(how="restart"):
    """It ends the sessions, so the administrator gets in again."""
    do(f"systemctl {how} oxhive")
    check(enter(), "the administrator gets in")
    check(wait(lambda: alerts().get("fresh"), 90), "Oxhive runs and watches")


def where(name="admins"):
    return next((d for d in alerts().get("destinations", []) if d["name"] == name), {})


def firing(key):
    return next((a for a in alerts().get("alerts", []) if a["key"] == key), None)


def task(what, method, path, body=None):
    s, v = api.task(method, path, body)
    good = s == 202 and v and v["state"] == "ok"
    check(good, what, "" if good else (s, v))


def settings(text):
    write(WATCH, text, "root:oxhive", "640")
    said = sh("runuser", "-u", "oxhive", "--", "/usr/lib/oxhive/oxhive-watch", "check", "--config", WATCH, "--data", "/var/lib/oxhive")
    check("is valid" in said, "the file is right:", said)
    restart()


def the_word(text):
    for name in ("mail.password", "admins.secret"):
        write(f"/etc/oxhive/{name}", text + "\n", "root:oxhive", "640")


def make(name):
    """A machine without a system, of this trial, and its number."""
    task(f"{name} is made", "POST", "/vms", {"settings": {"name": name, "cores": 1, "memory_mib": 128}, "disks": [{"size_gib": 1}]})
    return next(m["id"] for m in api.call("GET", "/vms")[1] if m["settings"]["name"] == name)


def process(vm):
    """The QEMU of that machine and no other one. Nothing if it is off."""
    found = []
    for p in glob.glob("/proc/[0-9]*/cmdline"):
        try:
            words = open(p, "rb").read().split(b"\0")
        except OSError:
            continue
        if b"qemu-system" in words[0] and any(w.split(b",")[0] == f"oxhive-{vm}".encode() for w in words):
            found.append(int(p.split("/")[2]))
    return found[0] if len(found) == 1 else None


def falls(vm):
    """It is started here, and its process ends by force, as when the system has no memory left."""
    task(f"machine {vm} starts", "POST", f"/vms/{vm}/power/start")
    pid = process(vm)
    # Alerts look every few seconds: a machine that they never saw running did not stop.
    time.sleep(25)
    cut(vm, pid)


def cut(vm, pid):
    if check(pid and process(vm) == pid, f"machine {vm} is process {pid}"):
        os.kill(pid, signal.SIGKILL)
        check(wait(lambda: not process(vm), 10), "and it is ended by force")


# ---- Chapter 70 ----

def told():
    check(not alerts()["destinations"], "at first nobody is told")
    if alerts().get("from_page"):
        trust(True)
        n = len(box())
        r = subprocess.run(["node", f"{HERE}/from-page.mjs", "mail", "people", "smtp.example.com", "Oxhive <oxhive@example.com>", "admins@example.com", "oxhive@example.com"],
            env=os.environ | {"PAGE": "http://127.0.0.1:8080", "PASSWORD": password(), "SECRET": WORD}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        check(r.returncode == 0, "in the page, mail is added, tried and removed", "" if r.returncode == 0 else "\n" + r.stdout)
        m = arrives("and its test arrives", "Test message", since=n)
        check("ESMTPSA" in m and "Authenticated sender: oxhive@example.com" in m, "with encryption and with its password")
        check(enter() and not alerts()["destinations"], "it is no longer in the list")
    said = re.search(r"^LINES (.*)$", press("lines"), re.M)
    mail = block(70, "[[email]]")
    the_word(WORD)
    if check(said, "the lines of the page"):
        settings(json.loads(said[1]))
        press("test", "admins")
        arrives("with the lines that the page gives, the test arrives", "Test message")
    n = len(box())
    settings(mail)
    press("test", "admins")
    m = arrives("with those of the chapter too, with encryption from the beginning (465)", "Test message", since=n)
    check("ESMTPSA" in m and "Authenticated sender: oxhive@example.com" in m, "it came with encryption and with its password")
    check(wait(lambda: where().get("last_sent"), 20) and not where().get("error"), "the page says that it was sent", where())
    print(m)

    n = len(box())
    settings(mail.replace('"implicit"', '"starttls"'))
    press("test", "admins")
    m = arrives("and with starttls (587)", "Test message", since=n)
    check("ESMTPSA" in m, "with encryption too")

    n = len(box())
    trust(False)
    settings(mail)
    press("test", "admins")
    check(wait(lambda: where().get("error"), 60), "nothing is sent to a server that nobody vouches for:", where().get("error"))
    write("/etc/oxhive/mail-ca.pem", open("/root/ca/ca.pem").read())
    settings(mail + 'ca_file = "mail-ca.pem"\n')
    press("test", "admins")
    arrives("and with its authority in ca_file it is", "Test message", since=n)
    trust(True)
    settings(mail)


def real():
    vm = make("falls")
    key = f"vm_stopped:{vm}"
    the_word("another word")
    restart()
    press("test", "admins")
    check(wait(lambda: where().get("error"), 60), "with a wrong password the page says why:", where().get("error"))
    n = len(box())
    falls(vm)
    began = time.time()
    a = wait(lambda: firing(key), 150)
    if not check(a, "a machine that nobody asked to stop is an alert", a):
        return
    print(f"     {time.time() - began:.0f} s after it fell")
    check(a["critical"] and a["acceptable"], "it is critical, and it can be accepted")
    print("     its page:", json.dumps(api.call("GET", f"/vms/{vm}")[1])[:900])
    time.sleep(20)
    check(len(box()) == n, "with the wrong password it does not arrive")
    the_word(WORD)
    restart()
    print(arrives("with the right one it arrives, though it is from before", "CRITICAL", since=n, seconds=900))
    n = len(box())
    task("it is started again", "POST", f"/vms/{vm}/power/start")
    print(arrives("and there is a message when it ends", "ENDED", since=n, seconds=300))
    check(not firing(key), "it is no longer among those under way")
    time.sleep(45)
    check(len(box()) == n + 1, "one message when it begins and one when it ends", len(box()) - n)
    task("it is stopped from here", "POST", f"/vms/{vm}/power/stop")
    time.sleep(75)
    check(not firing(key) and len(box()) == n + 1, "one that is stopped from here is not an alert")

    falls(vm)
    arrives("it falls again and it is told", "CRITICAL", since=n + 1)
    n = len(box())
    press("accept", "falls")
    check(wait(lambda: not firing(key), 20), "its alert ends")
    print(arrives("and the message says why", "ENDED", "the machine is meant to be stopped", since=n))
    time.sleep(100)
    check(not firing(key) and not process(vm) and len(box()) == n + 1, "with the machine off, it does not come back")

    s, v = api.task("POST", "/alerts/silences", {"target": key, "minutes": 60 * 24 * 31, "reason": "x"})
    check(v and v["state"] == "error", "a silence of 31 days is refused:", v and v.get("message"))
    # The message of the beginning goes out before anybody can silence it: what is silenced is its end, and what comes after.
    falls(vm)
    arrives("it falls once more", "CRITICAL", since=n + 1)
    n = len(box())
    press("silence", "falls", "Changing its disk")
    a = firing(key)
    check(a and a["silenced_until"], "it is still on the page, and it says until when it is silenced", a)
    task("it is started, silenced", "POST", f"/vms/{vm}/power/start")
    wait(lambda: not firing(key), 200)
    print(arrives("its beginning was told, so its end is told too, also silenced", "ENDED", since=n))
    check(len(box()) == n + 1, "and only that", len(box()) - n)
    n = len(box())
    cut(vm, process(vm))
    check(wait(lambda: firing(key), 150), "it falls while it is silenced")
    time.sleep(100)
    check(len(box()) == n, "and nobody is told", *box()[n:])
    press("end-silence", "Changing its disk")
    arrives("the silence is ended and it was still wrong, so now it is told", "CRITICAL", since=n)
    task("it is accepted", "POST", f"/alerts/{key}/accept")
    task("a silence of one minute", "POST", "/alerts/silences", {"target": key, "minutes": 1, "reason": ""})
    check(wait(lambda: not alerts()["silences"], 150), "a silence ends by itself")

    settings(f'[rules]\ndisabled = ["{key}"]\n\n' + block(70, "[[email]]"))
    n = len(box())
    falls(vm)
    time.sleep(100)
    check(not firing(key) and len(box()) == n, "with that rule off for that machine, there is no alert")


def from_inside():
    """The second exercise: a machine that its own user switches off. Its first sector waits, and gives the order that a system gives."""
    vm = make("inside")
    code = bytes([0xB9, 0x62, 0x02, 0xB4, 0x86, 0xCD, 0x15,  # wait 40 s
        0xBA, 0x04, 0x06, 0xB8, 0x00, 0x20, 0xEF, 0xF4, 0xEB, 0xFD])  # power off
    write("/var/tmp/sector", code.ljust(510, b"\0") + b"\x55\xaa")
    disks = [f for f in glob.glob(f"/var/lib/oxhive/vms/{vm}/**", recursive=True) if re.search(r"\.(qcow2|raw)$", f)]
    if not check(len(disks) == 1, "its disk", disks):
        return
    form = json.loads(do(f"qemu-img info --output=json '{disks[0]}'"))["format"]
    do(f"runuser -u oxhive -- qemu-io -f {form} -c 'write -s /var/tmp/sector 0 512' '{disks[0]}'")
    settings(block(70, "[[email]]"))
    n = len(box())
    task("it starts", "POST", f"/vms/{vm}/power/start")
    time.sleep(15)
    check(process(vm), "it runs")
    check(wait(lambda: not process(vm), 120), "it is switched off from inside")
    check(wait(lambda: firing(f"vm_stopped:{vm}"), 150), "that counts as not asked", firing(f"vm_stopped:{vm}"))
    arrives("and it is told", "CRITICAL", since=n)
    task("it is accepted", "POST", f"/alerts/vm_stopped:{vm}/accept")


# ---- Chapter 72 ----

def token(name, role, vms=None):
    s, v = api.call("POST", "/account/tokens", {"password": password(), "name": name, "days": 90, "access": {"role": role, "vms": vms}})
    found = next((x for x in v.values() if isinstance(x, str) and x.startswith("oxh_")), None) if isinstance(v, dict) else None
    check(found, f"a token of {role}", s)
    return found


def use(key):
    write(f"{HOME}/oxhive.token", key + "\n", "ana:ana", "600")
    code, said = ana(block(72, "header = "))
    check(code == 0, "the file for curl", said)


def scripts():
    config = open("/etc/oxhive/oxhive.toml").read()
    write("/etc/oxhive/oxhive.toml", config.replace('args = ["serve"]', f'args = ["serve", "--https", "0.0.0.0:8443", "--https-name", "{NODE}"]', 1), "root:oxhive", "640")
    restart()
    code, said = ana(block(72, "openssl s_client"))
    check(code == 0 and "sha256 Fingerprint" in said, "the certificate is brought", said)
    use(token("scripts", "administrator"))
    code, said = ana(block(72, "export OXHIVE="))
    check(code == 0 and "falls" in said, "the machines are listed", said)
    code, said = ana(block(72, "$OXHIVE/api/node "))
    v = json.loads(said) if code == 0 else {}
    check(v.get("hostname") == socket.gethostname() and v.get("cores") == os.cpu_count() and 0 < v["memory_used"] < v["memory_total"], "the node says how it is", said)
    # It has a name for NFS only once the system has used it.
    check(bool(v.get("nfs")) == os.path.exists("/sys/fs/nfs/net/nfs_client/identifier"), "and who it is for NFS", v.get("nfs"))
    code, said = ana(block(72, '"name": "web-01"'))
    check('{"task":' in said, "a machine is asked for", said)
    write(f"{HOME}/ox.sh", block(72, "ox_do() {"), "ana:ana")
    write(f"{HOME}/classroom.sh", block(72, "Makes the machines of a classroom"), "ana:ana")
    code, said = ana("bash classroom.sh")
    check(code == 0 and [l.strip() for l in said.split("\n")] == ["create: ok"] * 3, "the classroom is made", said)
    code, said = ana("bash classroom.sh")
    check(code == 0 and said == block(72, "class-01 is already there").strip(), "the second time there is nothing to do", said)
    first = next(m["id"] for m in api.call("GET", "/vms")[1] if m["settings"]["name"] == "class-01")
    lines = block(72, '&& echo "it is on"').replace("/vms/100/", f"/vms/{first}/")
    code, said = ana(lines)
    check(code == 0 and said.endswith("it is on"), "one is started", said)
    code, said = ana(lines)
    check(code != 0 and "already running" in said and "it is on" not in said, "the second time it fails, and says why", said)
    code, said = ana(block(72, 'select(.status == "running")'))
    on = sum(m["status"] == "running" for m in api.call("GET", "/vms")[1])
    check(code == 0 and said == str(on), "how many are on", said, on)
    code, said = ana(f". ./ox.sh; ox POST '/vms/{first}/power/stop?machine=another'")
    check(code != 0 and "is not the one that was shown" in said, "with the identity of another one, nothing is done", said)
    ana(f". ./ox.sh; ox_do POST /vms/{first}/power/stop")
    code, said = ana("curl -sS -K oxhive.curl https://smtp.example.com:8443/api/vms")
    check(code != 0 and "SSL" in said, "with another name, curl does not give its token", said)

    write(f"{HOME}/backups.py", block(72, "Fails if a machine has no backup"), "ana:ana")
    use(token("reports", "viewer"))
    machines = len(api.call("GET", "/vms")[1])
    code, said = ana("python3 backups.py")
    check(f"{machines} machines, {machines} without a recent backup" in said and code == 1, "before any backup", said)
    code, said = ana(f". ./ox.sh; ox_do POST /vms/{first}/power/start")
    check(code != 0 and "Your role does not allow this" in said, "a viewer starts nothing", said)
    cron("before any backup, cron runs it and sends what it said", f"{machines} without a recent backup")
    for m in api.call("GET", "/vms")[1]:
        task(f"backup of {m['settings']['name']}", "POST", f"/vms/{m['id']}/backups")
    code, said = ana("python3 backups.py")
    check(f"{machines} machines, 0 without a recent backup" in said and code == 0, "after them", said)
    cron("and after them too", "0 without a recent backup")


def other_names():
    """The block of chapter 90, line by line, with a machine of this trial instead of number 100."""
    use(token("other-names", "administrator"))
    id = make("old-hand")
    lines = [l for l in block(90, "# qm list").replace("/vms/100", f"/vms/{id}").split("\n") if l.strip()]
    check(lines.pop(0) == ". ./ox.sh" and len(lines) == 9, "the lines of the chapter", lines)
    for line in lines:
        code, said = ana(". ./ox.sh\n" + line)
        check(code == 0 and (not line.startswith("ox_do") or ": ok" in said), line, said[-600:])
    status, vm = api.call("GET", f"/vms/{id}")
    names = {m["settings"]["name"]: m["status"] for m in api.call("GET", "/vms")[1]}
    check(names.get("old-hand") == "stopped" and names.get("web-02") == "stopped", "the machine is off and has a copy", names)
    snapshots = json.dumps(api.call("GET", f"/vms/{id}/snapshots")[1])
    check("before-upgrade" in snapshots, "with its snapshot", snapshots)
    backups = json.dumps(api.call("GET", "/backups")[1])
    check('"old-hand"' in backups, "and its backup", len(backups))
    print("     its settings and disks:", json.dumps(vm)[:900])


def friday():
    """The fourth exercise of chapter 92: a script, and the two ways of making it fail."""
    write(f"{HOME}/friday.sh", block(92, "# Before the weekend"), "ana:ana")
    ids = [make(f"friday-{n}") for n in (1, 2)]
    for id in ids:
        task(f"{id} starts", "POST", f"/vms/{id}/power/start")
    on = sum(m["status"] == "running" for m in api.call("GET", "/vms")[1])
    use(token("friday", "operator"))
    code, said = ana("bash friday.sh")
    check(code == 0 and said.count(": ok") == 2 * on, "a snapshot and a backup of each one that is on, as an operator", on, said)
    code, said = ana("bash friday.sh")
    check(code == 1 and said.count(": ok") == on, "the second time the snapshots are there already, the backups are made, and it says that something failed", code, said)
    do("systemctl stop oxhive")
    code, said = ana("bash friday.sh")
    check(code == 2 and "could not be read" in said, "with a node that does not answer it says so", code, said)
    # The mistake that the answer warns of: the list asked in the loop.
    lines = block(92, "# Before the weekend").split("\n")
    wrong = "\n".join("true" if l.startswith("ids=") else l.replace("in $ids", "in $(ox GET /vms | jq -r '.[].id')") for l in lines)
    write(f"{HOME}/wrong.sh", wrong, "ana:ana")
    code, said = ana("bash wrong.sh")
    check(code == 0, "and the one with the list in the loop says that all went well", code, said)
    restart("start")
    for id in ids:
        task(f"{id} is stopped", "POST", f"/vms/{id}/power/stop")


def cron(what, words):
    """The line of the chapter, for the next minute instead of for eight o'clock."""
    line = block(72, "0 8 * * * ").strip()
    n = len(box("ana"))
    at = time.localtime(time.time() + 75)
    write("/var/tmp/crontab", f"{at.tm_min} {at.tm_hour} * * * {line.removeprefix('0 8 * * * ')}\n")
    do("crontab -u ana /var/tmp/crontab; systemctl start cron")
    print("     " + sh("crontab", "-l", "-u", "ana"))
    print(arrives(what, words, at="ana", seconds=200, since=n))
    do("crontab -u ana -r")


def hook():
    write(f"{HOME}/hook.py", block(72, "Receives the alerts of Oxhive"), "ana:ana")
    for path, owner, mode in ((f"{HOME}/hook.secret", "ana:ana", "600"), ("/etc/oxhive/hook.secret", "root:oxhive", "640")):
        write(path, "a secret of the trial 0123", owner, mode)
    out = open("/var/tmp/hook.out", "w")
    # Without runuser in between, this is the program itself, and ending it is ending it.
    listen = lambda: subprocess.Popen(["python3", "-u", "hook.py"], cwd=HOME, user="ana", group="ana", stdin=subprocess.DEVNULL, stdout=out, stderr=out)
    got = lambda: open("/var/tmp/hook.out").read()
    p = listen()
    try:
        settings(block(72, "[[webhooks]]") + "\n" + block(70, "[[email]]"))
        press("test", "operations")
        check(wait(lambda: got().strip() == block(72, "started | warning | Test message").strip(), 30), "the program writes the test", got())
        vm = make("hooked")
        key = f"vm_stopped:{vm}"
        n = len(box())
        falls(vm)
        check(wait(lambda: "started | critical | " in got(), 150), "it gets a real alert", got())
        arrives("and so does the mail", "CRITICAL", since=n)
        task("it is started", "POST", f"/vms/{vm}/power/start")
        check(wait(lambda: "ended | " in got(), 200), "and its end", got())
        time.sleep(20)
        p.terminate()
        p.wait()
        cut(vm, process(vm))
        wait(lambda: firing(key), 150)
        check(wait(lambda: where("operations").get("error"), 60), "nobody listens, and the page says it:", where("operations").get("error"))
        p = listen()
        check(wait(lambda: got().count("started | critical | ") == 2, 400), "the message arrives when somebody listens again", got())
        task("it is accepted", "POST", f"/alerts/{key}/accept")
    finally:
        p.terminate()


def prometheus():
    write("/etc/prometheus/oxhive.token", token("prometheus", "viewer"), "root:prometheus", "640")
    write("/etc/prometheus/oxhive.pem", open(f"{HOME}/oxhive.pem").read())
    write("/etc/prometheus/prometheus.yml", "global: { scrape_interval: 5s }\n" + block(72, "scrape_configs:"))
    print(do("promtool check config /etc/prometheus/prometheus.yml; systemctl restart prometheus; prometheus --version 2>&1 | head -1"))

    def ask(q):
        try:
            with urllib.request.urlopen("http://127.0.0.1:9090/api/v1/query?" + urllib.parse.urlencode({"query": q}), timeout=5) as r:
                return json.load(r)["data"]["result"]
        except OSError:
            return []

    up = lambda: [r["value"][1] for r in ask('up{job="oxhive"}')]
    check(wait(lambda: up() == ["1"], 90), "Prometheus reads the node", ask("up"))
    for name in re.findall(r"^oxhive_\w+", block(72, "oxhive_node_cpu_cores "), re.M):
        r = wait(lambda: ask(name), 30)
        check(r, name, r and r[0]["value"][1])
    r = ask("oxhive_node_cpu_cores")
    check(r and r[0]["value"][1] == str(os.cpu_count()), "the cores are those of this computer")
    print("     different figures:", len({r["metric"]["__name__"] for r in ask('{__name__=~"oxhive_.+"}')}))
    do("systemctl stop oxhive")
    check(wait(lambda: up() == ["0"] and ask("absent(oxhive_node_cpu_cores)"), 90), "with Oxhive stopped the figure is missing, and it is not a zero")
    restart("start")
    check(wait(lambda: ask("oxhive_node_cpu_cores"), 120), "and it comes back")


def lately():
    """The last 10 minutes, for whoever sees all and for a token of one machine."""
    ids = [m["id"] for m in api.call("GET", "/vms")[1]]
    s, v = wait(lambda: (lambda r: r if r[0] == 200 and len(r[1]["node"]["cpu"]) > 2 else None)(api.call("GET", "/history"))) or (0, {})
    if not check(s == 200 and v["interval"] == 5 and set(v["vms"]) == {str(i) for i in ids}, "the last 10 minutes, of the node and of every machine", list(v.get("vms", []))):
        return
    check(all(0 <= x <= 100 for x in v["node"]["cpu"] + v["node"]["memory"]) and len(v["node"]["cpu"]) <= 120, "in percent, and 120 figures at most", v["node"]["cpu"][-3:])
    key = token("one-machine", "viewer", [ids[0]])
    if len(ids) < 2 or not key:
        broke.append("two machines and a token are needed to see what is hidden")
        return

    def seen(path):
        with urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:8080/api" + path, headers={"authorization": "Bearer " + key}), timeout=10) as r:
            return json.load(r)

    v = seen("/history")
    check(set(v["vms"]) == {str(ids[0])} and not v["node"]["cpu"] and not v["node"]["memory"], "whoever sees one machine gets only that one", list(v["vms"]))
    v = seen("/node")
    check(v["cpu_percent"] is None and v["memory_used"] is None and v["memory_total"] > 0, "and not the load of the node", v)


def rest():
    """The other addresses of the tables of chapter 70, and what happens to the tokens at the end."""
    check(wait(lambda: api.call("GET", "/advice")[0] == 200, 120), "the advice")
    task("look again now", "POST", "/advice/refresh", {})
    for path in ("/advice/costs", "/advice/report?what=machines", "/advice/report?what=advice", "/node/metrics?range=hour", "/logs", "/logs/report", "/tasks"):
        s, v = api.call("GET", path)
        check(s == 200, path, str(v)[:160])
    first = api.call("GET", "/vms")[1][0]["id"]
    for span in ("hour", "day", "week", "month", "year"):
        check(api.call("GET", f"/vms/{first}/metrics?range={span}")[0] == 200, "the use of a machine in the last", span)
    lately()
    s, v = api.call("POST", "/advice/what-if", {"what": "add", "count": 10, "cores": 2, "memory_mib": 4096, "disk_gib": 20})
    check(s == 200, "what if there were ten more", str(v)[:300])
    asks = "curl -sS -o /dev/null -w '%{http_code}' -K oxhive.curl $OXHIVE/api/vms"
    check(ana(asks)[1] == "200", "the token works")
    s, v = api.call("PUT", "/account/password", {"current": password(), "new": "another long word for the trial"})
    check(s == 204, "the password is changed", s, v)
    check(ana(asks)[1] == "401", "and the tokens stopped working")


def main():
    if not enter():
        return broke.append("nobody gets in")
    mail_server()
    for part in (told, real, from_inside, scripts, other_names, friday, hook, prometheus, rest):
        print(f"\n== {part.__name__}", flush=True)
        try:
            part()
        except (Exception, SystemExit):
            broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
            print("BROKE", broke[-1], flush=True)


if __name__ == "__main__":
    if sys.argv[1:] != ["--throwaway"] or os.geteuid() != 0:
        sys.exit(__doc__)
    main()
    if failed or broke:
        print(sh("sh", "-c", "journalctl --no-pager -n 40 -u dovecot -u prometheus -u cron; tail -40 /var/lib/oxhive/logs/watch.log; tail -40 /var/log/mail.log"))
    print(f"{len(failed)} failed, {len(broke)} broke", *(f"\nFAIL {' '.join(map(str, f))[:400]}" for f in failed), *(f"\nBROKE {b[:600]}" for b in broke))
    # FAIL is of Oxhive. BROKE is of the trial, and proves nothing.
    sys.exit(1 if failed else 2 if broke else 0)
