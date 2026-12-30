#!/usr/bin/env python3
"""A server that answers what Oxhive asks of an ESXi, as the public documentation of VMware says that one does. It is not one, and a real one was
never used to write it: what it does not do like one, this cannot tell.

    pretended_esxi.py DIR ADDRESS

In DIR: `machines.json` with its machines, `state.json` with how it is now, which is read again for each question, `cert1.pem` and `cert2.pem`. It
writes in `asked` what it is asked for. bring.py makes all of it.

It has the only things that Oxhive may ask for. Whatever else would be a change there, and is written as such."""
import http.server, json, os, re, socketserver, ssl, sys, threading, time
import xml.etree.ElementTree as ET
from urllib.parse import parse_qs, unquote, urlsplit
from xml.sax.saxutils import escape

DIR, ADDRESS = sys.argv[1], sys.argv[2]
USER, PASSWORD = "reader", "a <password> & \"more\""
CLOCK, lock = {"at": 0.0}, threading.Lock()


def state():
    for _ in range(50):
        try:
            with open(f"{DIR}/state.json") as f:
                return json.load(f)
        except (OSError, ValueError):
            time.sleep(0.02)
    raise SystemExit("no state")


def machines():
    with open(f"{DIR}/machines.json") as f:
        return json.load(f)


def note(text):
    with lock, open(f"{DIR}/asked", "a") as f:
        f.write(f"{time.time():.1f} {text}\n")


def pace(n, rate):
    """All the connections share the line."""
    with lock:
        now = time.monotonic()
        CLOCK["at"] = max(CLOCK["at"], now) + n / rate
        rest = CLOCK["at"] - now
    if rest > 0:
        time.sleep(rest)


def prop(name, val, kind=""):
    return f'<propSet><name>{name}</name><val{f" xsi:type={chr(34)}{kind}{chr(34)}" if kind else ""}>{val}</val></propSet>'


# In which version of the API came each property that is asked for, and each kind of device that came late, with the general one that it is of
# (pyVmomi 8.0.3, _typeinfo_vim.py).
SINCE = {"config.instanceUuid": (4, 0), "summary.storage.committed": (4, 0), "state": (4, 0), "info": (4, 0), "error": (4, 0), "key": (4, 0), "parentVApp": (4, 1), "config.firmware": (5, 0), "config.keyId": (6, 5), "config.bootOptions.efiSecureBootEnabled": (6, 5)} | {
    p: (2, 0) for p in ("name", "parent", "snapshot", "runtime.powerState", "runtime.connectionState", "config.template", "config.guestId", "config.uuid", "config.changeVersion", "config.hardware.numCPU", "config.hardware.memoryMB", "config.hardware.device")}
LATE = {"VirtualNVMEController": ((6, 5), "VirtualController"), "VirtualVmxnet3Vrdma": ((6, 5), "VirtualVmxnet3"), "VirtualTPM": ((6, 7), "VirtualDevice"), "VirtualNVDIMM": ((6, 7), "VirtualDevice"), "VirtualNVDIMMController": ((6, 7), "VirtualController"),
        "VirtualPrecisionClock": ((7, 0), "VirtualDevice"), "VirtualWDT": ((7, 0), "VirtualDevice")}


def described(m):
    """Its definition, as the list of devices of vSphere has it."""
    out, kinds = [], []
    for d in m["disks"]:
        if d["controller"] not in kinds:
            kinds.append(d["controller"])
            out.append(f'<VirtualDevice xsi:type="{d["controller"]}"><key>{1000 + len(kinds)}</key><deviceInfo><label>Controller</label></deviceInfo></VirtualDevice>')
    for n, d in enumerate(m["disks"]):
        out.append(f'<VirtualDevice xsi:type="VirtualDisk"><key>{2000 + n}</key><deviceInfo><label>Hard disk {n + 1}</label></deviceInfo>'
                   f'<backing xsi:type="{d.get("backing", "VirtualDiskFlatVer2BackingInfo")}"><fileName>[store 1] {escape(m["name"])}/disk{n}.vmdk</fileName><thinProvisioned>true</thinProvisioned></backing>'
                   f'<controllerKey>{1001 + kinds.index(d["controller"])}</controllerKey><unitNumber>{n}</unitNumber><capacityInKB>{os.path.getsize(d["file"]) >> 10}</capacityInKB></VirtualDevice>')
    for n, c in enumerate(m["cards"]):
        out.append(f'<VirtualDevice xsi:type="{c["model"]}"><key>{4000 + n}</key><deviceInfo><label>Network adapter {n + 1}</label><summary>{escape(c["network"])}</summary></deviceInfo><macAddress>{c["address"]}</macAddress></VirtualDevice>')
    # What a machine of the newest version has besides.
    out += [f'<VirtualDevice xsi:type="{k}"><key>{n}</key><deviceInfo><label>{l}</label></deviceInfo></VirtualDevice>' for k, n, l in (("VirtualPrecisionClock", 19000, "Precision clock"), ("VirtualTPM", 11000, "Virtual TPM")) if k in m.get("more", [])]
    return "".join(out)


def of(m, s):
    power = "poweredOn" if m["key"] in s.get("on", []) else "poweredOff"
    # Without its storage a real one says no more than this.
    if m["key"] in s.get("lost", []):
        return (f'<objects><obj type="VirtualMachine">{m["key"]}</obj>' + prop("name", f'/vmfs/volumes/vsan:1/{m["key"]}.vmx') + prop("runtime.powerState", "poweredOff") + prop("runtime.connectionState", "inaccessible") + "</objects>")
    used = sum(os.stat(d["file"]).st_blocks * 512 for d in m["disks"])
    return (f'<objects><obj type="VirtualMachine">{m["key"]}</obj>' + prop("name", escape(m["name"])) + prop("runtime.powerState", power) + prop("runtime.connectionState", "connected") + prop("config.instanceUuid", f'5000-{m["key"]}') + prop("config.changeVersion", m.get("change", "1"))
            + prop("config.guestId", m.get("guest", "debian12_64Guest")) + prop("config.firmware", m["firmware"]) + prop("config.hardware.numCPU", "2") + prop("config.hardware.memoryMB", "1024") + prop("summary.storage.committed", used)
            + prop("config.hardware.device", described(m), "ArrayOfVirtualDevice") + "</objects>")


class Ask(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def say(self, status, body=b"", **head):
        body = body.encode() if isinstance(body, str) else body
        self.send_response(status)
        for k, v in head.items():
            self.send_header(k.replace("_", "-"), v)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def soap(self, status, inner, **head):
        self.say(status, '<?xml version="1.0"?><soapenv:Envelope xmlns:soapenv="http://schemas.xmlsoap.org/soap/envelope/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">'
                 f"<soapenv:Body>{inner}</soapenv:Body></soapenv:Envelope>", content_type="text/xml; charset=utf-8", **head)

    def fault(self, name):
        self.soap(500, f'<soapenv:Fault><faultcode>ServerFaultCode</faultcode><faultstring>refused</faultstring><detail><{name}Fault xmlns="urn:vim25"/></detail></soapenv:Fault>')

    def known(self, s):
        return f'vmware_soap_session="s{s["session"]}"' in self.headers.get("cookie", "")

    def do_POST(self):
        s, body = state(), self.rfile.read(int(self.headers.get("content-length", 0)))
        op = next(iter(next(e for e in ET.fromstring(body).iter() if e.tag.endswith("}Body"))))
        name = op.tag.split("}")[1]
        text = lambda n: next((e.text or "" for e in op.iter() if e.tag.split("}")[-1] == n), "")
        note(name)
        spoken = tuple(int(n) for n in (self.headers.get("soapaction", "").strip('"').rpartition("/")[2] or "0").split("."))
        answer = lambda inner, **head: self.soap(200, f'<{name}Response xmlns="urn:vim25">{inner}</{name}Response>', **head)
        back = lambda inner: answer(f"<returnval>{inner}</returnval>")
        if name == "RetrieveServiceContent":
            return back('<rootFolder type="Folder">ha-folder-root</rootFolder><propertyCollector type="PropertyCollector">ha-property-collector</propertyCollector><viewManager type="ViewManager">ViewManager</viewManager>'
                        '<about><fullName>VMware ESXi 8.0.3, pretended</fullName><apiVersion>8.0.3.0</apiVersion><apiType>HostAgent</apiType></about><sessionManager type="SessionManager">ha-sessionmgr</sessionManager><eventManager type="EventManager">ha-eventmgr</eventManager>')
        if name == "Login":
            if (text("userName"), text("password")) != (USER, PASSWORD):
                return self.fault("InvalidLogin")
            return answer("<returnval><key>1</key></returnval>", set_cookie=f'vmware_soap_session="s{s["session"]}"; Path=/; HttpOnly; Secure;')
        if not self.known(s):
            return self.fault("NotAuthenticated")
        all_ = machines()
        if name == "CreateContainerView":
            return back("view-1")
        if name == "CurrentTime":
            return back(time.strftime("%Y-%m-%dT%H:%M:%S.000000Z", time.gmtime()))
        if name == "QueryEvents":
            ran = next((e.text for e in op.iter() if e.tag.endswith("}entity") and e.text), "") in s.get("ran", [])
            return answer('<returnval xsi:type="VmPoweredOnEvent"><createdTime>2026-01-01T00:00:00Z</createdTime></returnval>' if ran else "")
        if name == "RetrievePropertiesEx":
            # Like the real one: whoever speaks to it as to an older version cannot ask for what came later, and gets nothing at all.
            if any(SINCE.get(e.text, (99, 0)) > spoken for e in op.iter() if e.tag.endswith("}pathSet")):
                return self.fault("InvalidProperty")
            what = text("obj")
            if what.startswith("lease-"):
                m = next(x for x in all_ if x["key"] == what[6:])
                urls = "".join(f'<deviceUrl><key>/{m["key"]}/{n}</key><url>https://*/nfc/{m["key"]}/{n}</url><sslThumbprint></sslThumbprint><disk>true</disk></deviceUrl>' for n in range(len(m["disks"])))
                return back(f'<objects><obj type="HttpNfcLease">{what}</obj>{prop("state", "ready")}{prop("info", f"<leaseTimeout>300</leaseTimeout>{urls}")}</objects>')
            text = "".join(of(m, s) for m in all_ if what in ("view-1", m["key"]))
            for kind, (came, base) in LATE.items():
                text = text.replace(f'xsi:type="{kind}"', f'xsi:type="{kind if came <= spoken else base}"')
            return back(text)
        if name == "ExportVm":
            key = text("_this")
            return self.fault("InvalidPowerState") if key in s.get("on", []) else back(f"lease-{key}")
        if name == "HttpNfcLeaseGetManifest":
            m = next(x for x in all_ if x["key"] == text("_this")[6:])
            return answer("".join(f'<returnval><key>/{m["key"]}/{n}</key><sha1>{d["sha1"]}</sha1><disk>true</disk></returnval>' for n, d in enumerate(m["disks"]) if "sha1" in d))
        if name == "HttpNfcLeaseProgress" and s.get("deaf"):
            return self.say(503)
        if name in ("Logout", "HttpNfcLeaseProgress", "HttpNfcLeaseComplete", "HttpNfcLeaseAbort"):
            return answer("")
        note(f"CHANGE {name}")
        self.fault("NotSupported")

    def do_GET(self):
        s, url = state(), urlsplit(self.path)
        note(f"GET {self.path} {self.headers.get('range', '')}")
        if not self.known(s):
            return self.say(401)
        if m := re.fullmatch(r"/nfc/([^/]+)/(\d+)", url.path):
            d = next(x for x in machines() if x["key"] == m[1])["disks"][int(m[2])]
            if d.get("cut"):
                self.send_response(200)
                self.send_header("content-length", str(os.path.getsize(d["whole"])))
                self.end_headers()
                self.close_connection = True
                return
            return self.give(d["whole"], 0, os.path.getsize(d["whole"]), 200, {})
        m, q = re.fullmatch(r"/folder/([^/]+)/disk(\d+)(-flat)?\.vmdk", url.path), parse_qs(url.query)
        x = m and next((x for x in machines() if x["name"] == unquote(m[1])), None)
        if not x or q != {"dcPath": ["ha-datacenter"], "dsName": ["store 1"]}:
            return self.say(404)
        if s.get("closed"):
            return self.say(403)
        d = x["disks"][int(m[2])]
        size = os.path.getsize(d["file"])
        if not m[3]:
            return self.say(200, f'# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\ncreateType="vmfs"\n\n# Extent description\nRW {size // 512} VMFS "disk{m[2]}-flat.vmdk"\n\nddb.thinProvisioned = "1"\n')
        r = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("range", ""))
        if not r or int(r[2]) >= size:
            return self.say(416 if r else 200, b"" if r else b"whole")
        self.give(d["file"], int(r[1]), int(r[2]) + 1, 206, {"content-range": f"bytes {r[1]}-{r[2]}/{size}", "last-modified": "Thu, 01 Jan 2026 00:00:00 GMT"})

    def give(self, path, at, end, status, head):
        self.send_response(status)
        for k, v in head.items():
            self.send_header(k, v)
        self.send_header("content-length", str(end - at))
        self.end_headers()
        rate = state()["rate"]
        with open(path, "rb") as f:
            f.seek(at)
            while at < end:
                part = f.read(min(65536, end - at))
                pace(len(part), rate)
                self.wfile.write(part)
                at += len(part)

    def refused(self):
        """Whatever else would change something there."""
        note(f"CHANGE {self.command} {self.path}")
        self.say(405)

    do_PUT = do_DELETE = do_HEAD = refused


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    request_queue_size = 64

    def finish_request(self, s, a):
        # In the thread of each one: whoever says nothing holds nobody.
        c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        c.load_cert_chain(f"{DIR}/cert{state()['cert']}.pem")
        s.settimeout(300)
        try:
            with c.wrap_socket(s, server_side=True) as t:
                Ask(t, a, self)
        except OSError:
            pass


Server((ADDRESS, 443), Ask).serve_forever()
