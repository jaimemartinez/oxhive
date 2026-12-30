//! Against a server made for this, which answers as the public documentation of each platform says.
//! No real one was used.

use super::super::backup::tests::Lab;
use super::*;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use sha2::Digest;
use std::sync::atomic::{AtomicBool, AtomicUsize};

const PASSWORD: &str = "not <really> & \"secret\"";

#[derive(Default)]
struct Pretend {
    /// What it was asked for: the method and the path, or the operation.
    asked: Mutex<Vec<String>>,
    disk: Vec<u8>,
    on: AtomicBool,
    /// It cuts the disk in half.
    cut: AtomicBool,
    /// It says another sum.
    lies: AtomicBool,
    /// It is asked this many times before the disks are ready.
    waits: AtomicUsize,
    /// The beginning of the disk as it is in its datastore. The rest are zeros.
    flat: Vec<u8>,
    /// Of the disk, in KiB. 0 is 1 GiB.
    kib: AtomicUsize,
    /// The account may not read the files of the datastore.
    closed: AtomicBool,
    /// Milliseconds for each piece.
    slow: AtomicUsize,
    /// Which session is good: those before have ended.
    session: AtomicUsize,
    /// Somebody turned it on for a moment.
    ran: AtomicBool,
    /// Its machines have 17 disks, in two controllers.
    many: AtomicBool,
    /// Which one it is, if it is not 8.0.
    version: Mutex<Option<(u32, u32)>>,
    /// Its machines have, besides, each kind of device that came late.
    late: AtomicBool,
    /// Its cards are on a distributed switch.
    switch: AtomicBool,
    /// It is vCenter, which knows the names of that.
    vcenter: AtomicBool,
    /// It has just been turned on.
    starting: AtomicBool,
    /// The storage of its second machine is not there.
    lost: AtomicBool,
}

impl Pretend {
    fn cookie(&self) -> String {
        match self.session.load(Ordering::Relaxed) {
            0 => "vmware_soap_session=\"abc\"".into(),
            n => format!("vmware_soap_session=\"abc{n}\""),
        }
    }

    fn kib(&self) -> usize {
        Some(self.kib.load(Ordering::Relaxed)).filter(|n| *n > 0).unwrap_or(1 << 20)
    }

    async fn folder(&self, path: &str, cookie: &str, range: &str) -> Response<Body> {
        if cookie != self.cookie() {
            return reply(401, "");
        }
        if self.closed.load(Ordering::Relaxed) {
            return reply(403, "");
        }
        let size = self.kib() << 10;
        match path {
            "/folder/a%20b/a.vmdk?dcPath=ha-datacenter&dsName=ds" => reply(200, format!("# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\ncreateType=\"vmfs\"\nRW {} VMFS \"a-flat.vmdk\"\n", size / 512)),
            "/folder/a%20b/a-flat.vmdk?dcPath=ha-datacenter&dsName=ds" => {
                let (from, to) = range.strip_prefix("bytes=").unwrap().split_once('-').unwrap();
                let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
                assert!(from <= to && to < size && to - from < 8 << 20);
                tokio::time::sleep(Duration::from_millis(self.slow.load(Ordering::Relaxed) as u64)).await;
                let body: Vec<u8> = (from..=to).map(|i| self.flat.get(i).copied().unwrap_or(0)).collect();
                Response::builder().status(206).header("content-range", format!("bytes {from}-{to}/{size}")).header("last-modified", "Thu, 01 Jan 2026 00:00:00 GMT").body(body.into()).unwrap()
            }
            _ => reply(404, ""),
        }
    }
}

struct Server {
    port: u16,
    fingerprint: String,
    state: Arc<Pretend>,
}

impl Server {
    async fn new(disk: Vec<u8>) -> Self {
        Self::with(disk, vec![]).await
    }

    async fn with(disk: Vec<u8>, flat: Vec<u8>) -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let (cert, key) = (made.cert.der().clone(), rustls::pki_types::PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into()));
        let fingerprint = sha2::Sha256::digest(&cert).iter().map(|b| format!("{b:02x}")).collect();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert], key).unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let state = Arc::new(Pretend { disk, flat, ..Default::default() });
        let s = state.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = l.accept().await {
                let (tls, s) = (tls.clone(), s.clone());
                tokio::spawn(async move {
                    // Whoever does not like the certificate hangs up here, before saying anything.
                    let Ok(tls) = tls.accept(tcp).await else { return };
                    let service = hyper::service::service_fn(move |r| {
                        let s = s.clone();
                        async move { Ok::<_, std::convert::Infallible>(s.answer(r).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls), service).await;
                });
            }
        });
        Self { port, fingerprint, state }
    }

    fn origin(&self, kind: Kind, user: &str, password: &str, fingerprint: Option<&str>) -> NewOrigin {
        NewOrigin { kind, address: format!("localhost:{}", self.port), user: user.into(), password: password.into(), fingerprint: fingerprint.map(Into::into) }
    }

    /// Nothing that changes anything there.
    fn only_read(&self) {
        for a in self.state.asked.lock().unwrap().iter() {
            let good = a.starts_with("GET ") || ["POST /api2/json/access/ticket", "RetrieveServiceContent", "Login", "Logout", "CreateContainerView", "RetrievePropertiesEx", "ContinueRetrievePropertiesEx", "ExportVm", "HttpNfcLeaseProgress", "HttpNfcLeaseGetManifest", "HttpNfcLeaseComplete", "HttpNfcLeaseAbort", "CurrentTime", "QueryEvents"].contains(&a.as_str());
            assert!(good, "it asked for {a}");
        }
    }
}

fn reply(status: u16, body: impl Into<Body>) -> Response<Body> {
    Response::builder().status(status).body(body.into()).unwrap()
}

impl Pretend {
    async fn answer(&self, r: Request<hyper::body::Incoming>) -> Response<Body> {
        let (head, body) = r.into_parts();
        let body = String::from_utf8(to_bytes(Body::new(body), 1 << 20).await.unwrap().to_vec()).unwrap();
        let path = head.uri.path_and_query().unwrap().to_string();
        let header = |n: &str| head.headers.get(n).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        if head.method == Method::POST && path == "/sdk" {
            return self.soap(&body, &header("cookie"), &header("soapaction"));
        }
        self.asked.lock().unwrap().push(format!("{} {path}", head.method));
        if path.starts_with("/folder/") {
            return self.folder(&path, &header("cookie"), &header("range")).await;
        }
        if path == "/nfc/1/disk-0.vmdk" {
            assert_eq!(header("cookie"), "vmware_soap_session=\"abc\"");
            let half = self.cut.load(Ordering::Relaxed);
            let parts: Vec<_> = self.disk[..if half { self.disk.len() / 2 } else { self.disk.len() }].chunks(1 << 16).map(|c| Ok(axum::body::Bytes::copy_from_slice(c))).chain(half.then(|| Err(std::io::Error::other("cut")))).collect();
            return reply(200, Body::from_stream(futures_util::stream::iter(parts)));
        }
        if path == "/api2/json/access/ticket" {
            let form: BTreeMap<String, String> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
            let good = form["username"] == "reader@pve" && form["password"] == PASSWORD;
            return if good { reply(200, json!({ "data": { "ticket": "PVE:reader@pve:1::x+/=", "CSRFPreventionToken": "1" } }).to_string()) } else { reply(401, "") };
        }
        if header("authorization") != "PVEAPIToken=reader@pve!oxhive=1111-2222" && header("cookie") != "PVEAuthCookie=PVE%3Areader%40pve%3A1%3A%3Ax%2B%2F%3D" {
            return reply(401, "");
        }
        let data = match path.as_str() {
            "/api2/json/version" => json!({ "version": "9.1.1", "release": "9.1" }),
            "/api2/json/access/permissions" => json!({ "/": { "VM.Audit": 1, "Sys.Audit": 1 }, "/vms/100": { "VM.PowerMgmt": 1 } }),
            "/api2/json/cluster/resources?type=vm" => json!([
                { "vmid": 100, "name": "web", "node": "pve", "type": "qemu", "status": "running", "maxcpu": 2, "maxmem": 512u64 << 20 },
                { "vmid": 101, "name": "box", "node": "pve", "type": "lxc", "status": "running" },
            ]),
            "/api2/json/nodes/pve/qemu/100/config?current=1" => json!({ "name": "web", "cores": 2, "memory": "512", "ostype": "l26", "boot": "order=virtio0", "virtio0": "local:100/a.qcow2,size=1G", "virtio1": "local:100/b.raw,size=2G", "net0": "virtio=BC:24:11:00:00:01,bridge=vmbr0", "hostpci0": "0000:01:00.0" }),
            _ => return reply(501, ""),
        };
        reply(200, json!({ "data": data }).to_string())
    }

    fn soap(&self, body: &str, cookie: &str, action: &str) -> Response<Body> {
        let doc = roxmltree::Document::parse(body).unwrap();
        let op = doc.descendants().find(|n| n.tag_name().name() == "Body").unwrap().first_element_child().unwrap();
        let (name, text) = (op.tag_name().name(), |n: &str| op.descendants().find(|c| c.tag_name().name() == n).and_then(|c| c.text()).unwrap_or_default().to_string());
        assert_eq!(op.tag_name().namespace(), Some("urn:vim25"));
        self.asked.lock().unwrap().push(name.into());
        let envelope = |inner: &str| format!(r#"<?xml version="1.0"?><soapenv:Envelope xmlns:soapenv="http://schemas.xmlsoap.org/soap/envelope/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema"><soapenv:Body>{inner}</soapenv:Body></soapenv:Envelope>"#);
        let fault = |name: &str| reply(500, envelope(&format!(r#"<soapenv:Fault><faultcode>ServerFaultCode</faultcode><faultstring>no</faultstring><detail><{name}Fault xmlns="urn:vim25"/></detail></soapenv:Fault>"#)));
        if !["RetrieveServiceContent", "Login"].contains(&name) && cookie != self.cookie() {
            return fault("NotAuthenticated");
        }
        if self.starting.load(Ordering::Relaxed) {
            return reply(503, "Service Unavailable");
        }
        let off = !self.on.load(Ordering::Relaxed);
        let prop = |name: &str, val: &str| format!("<propSet><name>{name}</name><val>{val}</val></propSet>");
        let sum = |b: &[u8]| sha1::Sha1::digest(b).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let speech = action.trim_matches('"').strip_prefix("urn:vim25/").and_then(|v| v.split_once('.')).map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap())).unwrap();
        let version = self.version.lock().unwrap().unwrap_or((8, 0));
        if speech > version {
            return reply(500, envelope("<soapenv:Fault><faultcode>x</faultcode><faultstring>some reason</faultstring></soapenv:Fault>"));
        }
        let inner = match name {
            "RetrieveServiceContent" => "<rootFolder type=\"Folder\">ha-folder-root</rootFolder><propertyCollector type=\"PropertyCollector\">ha-property-collector</propertyCollector><viewManager type=\"ViewManager\">ViewManager</viewManager><about><fullName>VMware ESXi 8.0.3 build-1</fullName><apiVersion>VERSION</apiVersion><apiType>HostAgent</apiType></about><sessionManager type=\"SessionManager\">ha-sessionmgr</sessionManager><eventManager type=\"EventManager\">ha-eventmgr</eventManager>".replace("VERSION", &format!("{}.{}", version.0, version.1)).replace("HostAgent", if self.vcenter.load(Ordering::Relaxed) { "VirtualCenter" } else { "HostAgent" }),
            "CurrentTime" => "2026-01-02T03:04:05.678901Z".into(),
            "QueryEvents" => {
                assert_eq!((text("beginTime").as_str(), text("entity").trim()), ("2026-01-02T03:04:05.678901Z", ""));
                let ran = if self.ran.load(Ordering::Relaxed) { r#"<returnval xsi:type="VmPoweredOnEvent"><createdTime>2026-01-02T04:00:00Z</createdTime></returnval>"# } else { "" };
                return reply(200, envelope(&format!(r#"<QueryEventsResponse xmlns="urn:vim25"><returnval xsi:type="VmReconfiguredEvent"/>{ran}</QueryEventsResponse>"#)));
            }
            "Login" if text("userName") == "reader" && text("password") == PASSWORD => {
                let mut r = reply(200, envelope("<LoginResponse xmlns=\"urn:vim25\"><returnval><key>1</key></returnval></LoginResponse>"));
                r.headers_mut().insert("set-cookie", format!("{}; Path=/; HttpOnly; Secure;", self.cookie()).parse().unwrap());
                return r;
            }
            "Login" => return fault("InvalidLogin"),
            "CreateContainerView" if text("type") == "DistributedVirtualPortgroup" => "session[1]view-2".into(),
            "CreateContainerView" => "session[1]view-1".into(),
            // One that it does not know, or that came later than the version that it is spoken to as, and a real one answers nothing.
            "RetrievePropertiesEx" if op.descendants().filter(|n| n.tag_name().name() == "pathSet").any(|n| !matches!(since(n.text().unwrap()), Some(v) if v <= speech)) => return fault("InvalidProperty"),
            "RetrievePropertiesEx" if text("obj") == "session[1]view-2" => format!("<objects><obj type=\"DistributedVirtualPortgroup\">dvportgroup-7</obj>{}{}</objects>", prop("key", "dvportgroup-7"), prop("name", "Office &amp; co")),
            "RetrievePropertiesEx" if text("obj") == "lease-1" => {
                let waits = self.waits.load(Ordering::Relaxed);
                self.waits.store(waits.saturating_sub(1), Ordering::Relaxed);
                let state = prop("state", if waits > 0 { "initializing" } else { "ready" });
                let info = "<leaseTimeout>300</leaseTimeout><deviceUrl><key>/1/ISO</key><url>https://*/nfc/1/no.iso</url><disk>false</disk></deviceUrl><deviceUrl><key>/1/VirtualDisk0</key><importKey>a</importKey><url>https://*:PORT/nfc/1/disk-0.vmdk</url><sslThumbprint></sslThumbprint><disk>true</disk></deviceUrl>";
                format!("<objects><obj type=\"HttpNfcLease\">lease-1</obj>{state}{}</objects>", if waits > 0 { String::new() } else { prop("info", &info.replace("PORT", &text("port"))) })
            }
            "RetrievePropertiesEx" if text("obj") == "1" => format!("<objects><obj type=\"VirtualMachine\">1</obj>{}{}{}</objects>", prop("runtime.powerState", if off { "poweredOff" } else { "poweredOn" }), prop("config.instanceUuid", "50000000-1111"), prop("config.changeVersion", "1")),
            "RetrievePropertiesEx" | "ContinueRetrievePropertiesEx" => {
                let first = name == "RetrievePropertiesEx";
                let mut device = r#"<VirtualDevice xsi:type="VirtualDisk"><key>2000</key><deviceInfo><label>Hard disk 1</label></deviceInfo><backing xsi:type="VirtualDiskFlatVer2BackingInfo"><fileName>[ds] a b/a.vmdk</fileName></backing><controllerKey>1000</controllerKey><unitNumber>0</unitNumber><capacityInKB>SIZE</capacityInKB></VirtualDevice><VirtualDevice xsi:type="VirtualVmxnet3"><deviceInfo><summary>VM Network</summary></deviceInfo><macAddress>00:50:56:00:00:01</macAddress></VirtualDevice>"#.replace("SIZE", &self.kib().to_string());
                if self.many.load(Ordering::Relaxed) {
                    let (one, card) = device.split_at(device.find("</VirtualDevice>").unwrap() + "</VirtualDevice>".len());
                    let at = |c: u32, n: u32| one.replace("<controllerKey>1000", &format!("<controllerKey>{}", 1000 + c)).replace("<unitNumber>0", &format!("<unitNumber>{n}")).replace("Hard disk 1", &format!("disk {c}:{n}"));
                    device = (0..2).map(|n| at(1, n)).chain((0..16).filter(|n| *n != 7).rev().map(|n| at(0, n))).collect::<String>() + card;
                }
                if self.switch.load(Ordering::Relaxed) {
                    // As a real ESXi 7.0 says it.
                    device = device.replace("<summary>VM Network</summary></deviceInfo>", r#"<summary>DVSwitch: 50 2c 56 bf 00 00 00 00-00 00 00 00 00 00 00 00</summary></deviceInfo><backing xsi:type="VirtualEthernetCardDistributedVirtualPortBackingInfo"><port><switchUuid>50 2c 56 bf 00 00 00 00-00 00 00 00 00 00 00 00</switchUuid><portgroupKey>dvportgroup-7</portgroupKey></port></backing>"#);
                }
                if self.late.load(Ordering::Relaxed) {
                    for (kind, base, came) in [("VirtualNVMEController", "VirtualController", (6, 5)), ("VirtualTPM", "VirtualDevice", (6, 7)), ("VirtualNVDIMM", "VirtualDevice", (6, 7)), ("VirtualPrecisionClock", "VirtualDevice", (7, 0))] {
                        if came <= version {
                            device += &format!(r#"<VirtualDevice xsi:type="{}"><key>31000</key><deviceInfo><label>{kind}</label></deviceInfo></VirtualDevice>"#, if came <= speech { kind } else { base });
                        }
                    }
                }
                if !first && self.lost.load(Ordering::Relaxed) {
                    let inner = format!("<objects><obj type=\"VirtualMachine\">2</obj>{}{}{}</objects>", prop("name", "/vmfs/volumes/vsan:1/a.vmx"), prop("runtime.powerState", "poweredOff"), prop("runtime.connectionState", "inaccessible"));
                    return reply(200, envelope(&format!("<{name}Response xmlns=\"urn:vim25\"><returnval>{inner}</returnval></{name}Response>")));
                }
                let (id, title, state) = if first { ("1", "Old server &amp; co", if off { "poweredOff" } else { "poweredOn" }) } else { ("2", "another", "poweredOn") };
                format!("{}<objects><obj type=\"VirtualMachine\">{id}</obj>{}{}{}{}{}<propSet><name>config.hardware.device</name><val xsi:type=\"ArrayOfVirtualDevice\">{device}</val></propSet></objects>", if first { "<token>1</token>" } else { "" },
                    prop("name", title), prop("runtime.powerState", state) + &prop("runtime.connectionState", "connected"), prop("config.hardware.numCPU", "1"), prop("config.hardware.memoryMB", "256"), prop("config.guestId", "debian12_64Guest"))
            }
            "ExportVm" if !off => return fault("InvalidPowerState"),
            "ExportVm" => "lease-1".into(),
            "HttpNfcLeaseGetManifest" => format!("<key>/1/VirtualDisk0</key><sha1>{}</sha1><disk>true</disk>", if self.lies.load(Ordering::Relaxed) { "0".repeat(40) } else { sum(&self.disk) }),
            _ => String::new(),
        };
        reply(200, envelope(&format!("<{name}Response xmlns=\"urn:vim25\"><returnval>{inner}</returnval></{name}Response>")))
    }
}

async fn image(lab: &Lab, gib: u32, name: &str, options: &[&str]) -> PathBuf {
    let (raw, to) = (lab.1.join("source.raw"), lab.1.join(name));
    let f = std::fs::File::create(&raw).unwrap();
    f.set_len(u64::from(gib) << 30).unwrap();
    {
        use std::io::Write;
        (&f).write_all(&[gib as u8; 100_000]).unwrap();
    }
    let mut args = vec!["convert", "-f", "raw"];
    args.extend(options);
    args.extend([raw.to_str().unwrap(), to.to_str().unwrap()]);
    qemu::img(&lab.0.tools, args).await.unwrap();
    std::fs::remove_file(raw).unwrap();
    to
}

/// The password is nowhere below `dir`.
fn not_written(dir: &Path) {
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        if f.file_type().unwrap().is_dir() {
            not_written(&f.path());
        } else if f.metadata().is_ok_and(|m| m.len() < 1 << 20)
            && let Ok(b) = std::fs::read(f.path())
        {
            let text = String::from_utf8_lossy(&b);
            assert!(!text.contains("1111-2222") && !text.contains("not <really>") && !text.contains("vmware_soap_session"), "{}", f.path().display());
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_said_until_the_certificate_is_accepted() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::new(vec![]).await;
    let open = |f: Option<String>| m.open_origin(s.origin(Kind::Proxmox, "reader@pve!oxhive", "1111-2222", f.as_deref()), "ana", true);
    let v = open(None).await.unwrap();
    assert_eq!(v["certificate"]["sha256"].as_str().unwrap().replace(':', "").to_ascii_lowercase(), s.fingerprint, "{v}");
    let e = open(Some("ab".repeat(32))).await.unwrap_err();
    assert!(e.message.contains("Nothing was sent"), "{}", e.message);
    assert!(open(Some("ab".into())).await.is_err());
    assert!(s.state.asked.lock().unwrap().is_empty(), "it spoke before");
    // Outside the tests this very node is not a platform.
    assert!(m.open_origin(s.origin(Kind::Proxmox, "reader@pve", "x", None), "ana", false).await.unwrap_err().message.contains("same node"));
    assert!(open(Some(s.fingerprint.clone())).await.unwrap()["id"].is_string());
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_of_proxmox_comes_with_the_files_of_its_disks() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::new(vec![]).await;
    let f = Some(s.fingerprint.as_str());
    for (user, password, why) in [("reader@pve", "wrong", "does not accept"), ("reader@pve!oxhive", "wrong", "does not accept"), ("reader", PASSWORD, "realm")] {
        let e = m.open_origin(s.origin(Kind::Proxmox, user, password, f), "ana", true).await.unwrap_err();
        assert!(e.message.contains(why) && !e.message.contains(password), "{}", e.message);
    }
    m.open_origin(s.origin(Kind::Proxmox, "reader@pve", PASSWORD, f), "ana", true).await.unwrap();
    let v = m.open_origin(s.origin(Kind::Proxmox, "reader@pve!oxhive", "1111-2222", f), "ana", true).await.unwrap();
    assert_eq!((&v["name"], &v["more"], &v["machines"][1]["why_not"]), (&json!("Proxmox VE 9.1.1"), &json!(["VM.PowerMgmt"]), &json!("It is a container and not a machine")));
    let id = v["id"].as_str().unwrap();
    // It is of whoever connected.
    assert!(m.origin_view(id, "eva").await.is_err() && m.origin_machine(id, "100", "eva").await.is_err() && m.close_origin(id, "eva").await.is_err());
    assert!(m.origin_machine(id, "101", "ana").await.is_err());
    let d = m.origin_machine(id, "100", "ana").await.unwrap();
    assert!(d["fetch"] == false && d["left"][0].as_str().unwrap().contains("PCI") && d["disks"][1]["size"] == 2u64 << 30, "{d}");

    let dir = m.import_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::rename(image(&lab, 1, "a.qcow2", &["-O", "qcow2"]).await, dir.join("a.qcow2")).unwrap();
    std::fs::rename(image(&lab, 2, "b.raw", &["-O", "raw"]).await, dir.join("b.raw")).unwrap();
    let bring = |images: &[&str]| NewBring { id: Some(200), name: None, images: images.iter().map(|s| s.to_string()).collect(), locations: vec![], networks: None, start: false };
    for (images, why) in [(&[][..], "export its disks"), (&["a.qcow2"], "2 disks"), (&["b.raw", "a.qcow2"], "is of another disk"), (&["a.qcow2", "a.qcow2"], "twice"), (&["a.qcow2", "../b.raw"], "")] {
        let e = m.bring(id, "100", "ana", bring(images)).await.unwrap_err();
        assert!(e.message.contains(why), "{images:?}: {}", e.message);
    }
    assert!(m.entry(200).is_err() && dir.join("a.qcow2").exists());
    assert_eq!(m.bring(id, "100", "ana", bring(&["a.qcow2", "b.raw"])).await.unwrap(), 200);
    let vm = m.entry(200).unwrap().vm();
    assert_eq!((vm.settings.name.as_str(), vm.settings.cores, vm.settings.memory_mib), ("web", 2, 512));
    assert_eq!(vm.disks.iter().map(|d| (d.size_gib, d.bus)).collect::<Vec<_>>(), [(1, Bus::Virtio), (2, Bus::Virtio)]);
    assert!(!dir.join("a.qcow2").exists() && !dir.join("b.raw").exists());
    m.close_origin(id, "ana").await.unwrap();
    assert!(m.origin_view(id, "ana").await.is_err());
    s.only_read();
    not_written(&lab.1);
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn of_one_without_its_storage_nothing_is_made_up() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::new(vec![]).await;
    s.state.lost.store(true, Ordering::Relaxed);
    let v = m.open_origin(s.origin(Kind::Vsphere, "reader", PASSWORD, Some(&s.fingerprint)), "ana", true).await.unwrap();
    let (id, all) = (v["id"].as_str().unwrap(), v["machines"].as_array().unwrap());
    assert!(all[0]["why_not"].is_null() && all[0]["memory_mib"] == 256);
    assert!(all[1]["why_not"].as_str().unwrap().contains("storage") && all[1]["memory_mib"].is_null() && all[1]["cores"].is_null(), "{v}");
    assert!(m.origin_machine(id, "2", "ana").await.unwrap_err().message.contains("storage"));
    let e = m.bring(id, "2", "ana", serde_json::from_value(json!({})).unwrap()).await.unwrap_err();
    assert!(e.message.contains("storage"), "{}", e.message);
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_of_esxi_that_is_off_comes_with_its_disks() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let disk = std::fs::read(image(&lab, 1, "a.vmdk", &["-O", "vmdk", "-o", "subformat=streamOptimized"]).await).unwrap();
    let s = Server::new(disk).await;
    let f = Some(s.fingerprint.as_str());
    assert!(m.open_origin(s.origin(Kind::Vsphere, "reader", "wrong", f), "ana", true).await.unwrap_err().message.contains("does not accept"));
    let v = m.open_origin(s.origin(Kind::Vsphere, "reader", PASSWORD, f), "ana", true).await.unwrap();
    assert_eq!((v["machines"].as_array().unwrap().len(), &v["machines"][0]["name"], &v["name"]), (2, &json!("Old server & co"), &json!("VMware ESXi 8.0.3 build-1")));
    let id = v["id"].as_str().unwrap();
    let bring = || m.bring(id, "1", "ana", NewBring { id: Some(200), name: None, images: vec![], locations: vec![], networks: serde_json::from_value(json!([{ "card": 0, "keep_address": true, "mode": "user" }])).unwrap(), start: false });

    s.state.on.store(true, Ordering::Relaxed);
    assert!(bring().await.unwrap_err().message.contains("not off"));
    assert!(!s.state.asked.lock().unwrap().contains(&"ExportVm".to_string()), "it was known already");
    s.state.on.store(false, Ordering::Relaxed);
    for (flag, why) in [(&s.state.cut, "cut the connection"), (&s.state.lies, "did not arrive as it was sent")] {
        flag.store(true, Ordering::Relaxed);
        let e = bring().await.unwrap_err();
        assert!(e.message.contains(why), "{}", e.message);
        flag.store(false, Ordering::Relaxed);
        assert_eq!(s.state.asked.lock().unwrap().last().unwrap(), "HttpNfcLeaseAbort", "it is given back");
    }
    assert!(m.entry(200).is_err());
    s.state.waits.store(2, Ordering::Relaxed);
    assert_eq!(bring().await.unwrap(), 200);
    let vm = m.entry(200).unwrap().vm();
    assert_eq!((vm.settings.name.as_str(), vm.disks.len(), vm.disks[0].size_gib, vm.disks[0].bus), ("Old-server---co", 1, 1, Bus::Sata));
    assert_eq!(vm.settings.networks[0].model, Some(crate::model::CardModel::Vmxnet3), "the one that it had");
    assert!(s.state.asked.lock().unwrap().contains(&"HttpNfcLeaseComplete".to_string()));
    m.start(200).await.unwrap();
    m.stop(200).await.unwrap();
    let vm = m.entry(200).unwrap().vm();
    assert_eq!(vm.mac(&vm.settings.networks[0]), "00:50:56:00:00:01", "it was asked to keep it");
    let again = m.bring(id, "1", "ana", NewBring { id: Some(201), name: None, images: vec![], locations: vec![], networks: serde_json::from_value(json!([{ "card": 0, "keep_address": true, "mode": "user" }])).unwrap(), start: false }).await.unwrap_err();
    assert!(again.message.contains("00:50:56:00:00:01") && m.entry(201).is_err(), "{}", again.message);
    let seen = m.origin_view(id, "ana").await.unwrap()["machines"][0].clone();
    assert!(seen["failed"].as_str().unwrap().contains("00:50:56:00:00:01") && seen["arriving"].is_null(), "{seen}");
    let room = |n: usize| serde_json::from_value::<Asked>(json!({ "machines": vec![json!({ "machine": "1" }); n] })).unwrap();
    // Two at the same moment with one address: the first one keeps it until it is here or gives up.
    let d = Detail { cards: vec![(0, Card { model: None, address: Some("00:50:56:00:00:09".into()), network: None, port_group: None })], ..Default::default() };
    let cards = d.cards_here(Some(serde_json::from_value(json!([{ "card": 0, "keep_address": true, "mode": "user" }])).unwrap())).unwrap();
    let asked = AskedOne { machine: "9".into(), images: vec![], locations: vec![], start: false };
    let coming = Coming { busy: Busy::new(Job::Import), arrived: AtomicBool::new(false), waits: AtomicBool::new(true) };
    let first = m.hold_room(&d, &asked, &cards, &coming).await.unwrap();
    assert!(m.hold_room(&d, &asked, &cards, &coming).await.is_err_and(|e| e.message.contains("00:50:56:00:00:09")));
    drop(first);
    assert!(m.hold_room(&d, &asked, &cards, &coming).await.is_ok());
    let r = m.origin_room(id, "ana", room(3)).await.unwrap();
    assert!(r["places"].as_array().unwrap().len() == 1 && r["places"][0]["needs"] == 5u64 << 30, "three disks of 1 GiB, and two that come at once: {r}");
    assert!(m.origin_room(id, "ana", room(0)).await.is_err() && m.origin_room(id, "ana", room(201)).await.is_err() && m.origin_room(id, "eva", room(1)).await.is_err());
    m.close_origin(id, "ana").await.unwrap();
    assert_eq!(s.state.asked.lock().unwrap().last().unwrap(), "Logout");
    s.only_read();
    not_written(&lab.1);
    let left: Vec<_> = std::fs::read_dir(lab.1.join("vms")).unwrap().flatten().map(|f| f.file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
    assert!(left.is_empty(), "{left:?}");
    lab.end().await;
}

/// Looks as the server does, until it is so.
/// In which version came each property that is asked for (pyVmomi has it for all of them).
fn since(path: &str) -> Option<(u32, u32)> {
    Some(match path {
        "name" | "parent" | "snapshot" | "runtime.powerState" | "runtime.connectionState" | "config.template" | "config.guestId" | "config.uuid" | "config.changeVersion" => (2, 0),
        "config.hardware.numCPU" | "config.hardware.memoryMB" | "config.hardware.device" => (2, 0),
        "key" | "state" | "info" | "error" | "config.instanceUuid" | "summary.storage.committed" => (4, 0),
        "parentVApp" => (4, 1),
        "config.firmware" => (5, 0),
        "config.keyId" | "config.bootOptions.efiSecureBootEnabled" => (6, 5),
        _ => return None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_distributed_switch_is_said_by_its_name_or_not_at_all() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::with(vec![], flat()).await;
    s.state.switch.store(true, Ordering::Relaxed);
    for (vcenter, network, inside) in [(false, "A distributed switch of its vCenter", json!("dvportgroup-7")), (true, "Office & co", Value::Null)] {
        s.state.vcenter.store(vcenter, Ordering::Relaxed);
        let v = m.open_origin(s.origin(Kind::Vsphere, "reader", PASSWORD, Some(&s.fingerprint)), "ana", true).await.unwrap();
        let id = v["id"].as_str().unwrap();
        let d = m.origin_machine(id, "1", "ana").await.unwrap();
        assert_eq!((&d["cards"][0]["network"], &d["cards"][0]["port_group"]), (&json!(network), &inside), "{d}");
        m.close_origin(id, "ana").await.unwrap();
    }
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_version_is_spoken_to_as_what_it_is() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::with(vec![], flat()).await;
    s.state.kib.store(64 << 10, Ordering::Relaxed);
    s.state.late.store(true, Ordering::Relaxed);
    let open = || m.open_origin(s.origin(Kind::Vsphere, "reader", PASSWORD, Some(&s.fingerprint)), "ana", true);
    for (version, tpm, unknown) in [((6, 0), false, 0), ((6, 5), false, 0), ((6, 7), true, 0), ((7, 0), true, 1), ((8, 0), true, 1)] {
        *s.state.version.lock().unwrap() = Some(version);
        let v = open().await.unwrap();
        let id = v["id"].as_str().unwrap();
        let d = m.origin_machine(id, "1", "ana").await.unwrap();
        let left: Vec<_> = d["left"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
        assert!(d["tpm"] == tpm && d["meanwhile"]["can"] == true, "{version:?}: {d}");
        assert_eq!((left.iter().filter(|l| l.contains("not known here")).count(), left.iter().any(|l| l.contains("NVDIMM"))), (unknown, tpm), "{version:?}: {left:?}");
        m.close_origin(id, "ana").await.unwrap();
    }
    *s.state.version.lock().unwrap() = Some((5, 5));
    let e = open().await.unwrap_err();
    assert!(e.message.contains("as to a vSphere 6.0") && e.message.contains("some reason"), "{}", e.message);
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_with_too_many_disks_is_refused_before_anything_comes() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::with(vec![], flat()).await;
    let open = || m.open_origin(s.origin(Kind::Vsphere, "reader", PASSWORD, Some(&s.fingerprint)), "ana", true);
    s.state.starting.store(true, Ordering::Relaxed);
    let e = open().await.unwrap_err();
    assert!(e.message.contains("just been turned on") && e.message.contains("try again"), "{}", e.message);
    s.state.starting.store(false, Ordering::Relaxed);
    s.state.many.store(true, Ordering::Relaxed);
    let v = open().await.unwrap();
    let id = v["id"].as_str().unwrap();
    let d = m.origin_machine(id, "1", "ana").await.unwrap();
    let names: Vec<_> = d["disks"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap()).collect();
    assert_eq!((names.len(), names[0], names[7], names[14], names[15], names[16]), (17, "disk 0:0", "disk 0:8", "disk 0:15", "disk 1:0", "disk 1:1"));
    let why = format!("It has 17 disks, and a machine can have {} here at most", crate::model::MAX_DISKS);
    assert!(d["fetch"] == false && d["why_not"].as_str().unwrap().starts_with(&why), "{d}");
    for start in [false, true] {
        let e = m.bring(id, "1", "ana", NewBring { start, ..while_it_arrives(json!([])) }).await.unwrap_err();
        assert!(e.message.starts_with(&why) && m.entry(200).is_err(), "{}", e.message);
    }
    assert!(!s.state.asked.lock().unwrap().iter().any(|a| a == "ExportVm" || a.contains("/folder/")));
    s.only_read();
    lab.end().await;
}

async fn until(m: &Arc<Manager>, id: u32, what: &str, is: impl Fn(Option<&Value>) -> bool) {
    let (e, end) = (m.entry(id).unwrap(), Instant::now() + Duration::from_secs(120));
    loop {
        let seen = e.arriving_view();
        if is(seen.as_ref()) {
            return;
        }
        assert!(Instant::now() < end, "{what}: {seen:?}");
        let _ = m.tend(&e).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn while_it_arrives(networks: Value) -> NewBring {
    serde_json::from_value(json!({ "id": 200, "start": true, "networks": networks })).unwrap()
}

/// Different in each piece, so that one out of place is noticed, and with its last sector written.
fn flat() -> Vec<u8> {
    let mut all: Vec<u8> = (0..64usize << 20).map(|i| if i < 20 << 20 { ((i >> 12) % 251) as u8 + 1 } else { 0 }).collect();
    let end = all.len();
    all[end - 512..].fill(0xee);
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_esxi_runs_here_while_its_disks_arrive() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::with(vec![], flat()).await;
    s.state.kib.store(64 << 10, Ordering::Relaxed);
    let v = m.open_origin(s.origin(Kind::Vsphere, "reader", PASSWORD, Some(&s.fingerprint)), "ana", true).await.unwrap();
    let id = v["id"].as_str().unwrap();
    let keep = json!([{ "card": 0, "keep_address": true, "mode": "user" }]);

    s.state.closed.store(true, Ordering::Relaxed);
    let d = m.origin_machine(id, "1", "ana").await.unwrap();
    assert!(d["meanwhile"]["can"] == false && d["meanwhile"]["why"].as_str().unwrap().contains("Low level file operations"), "{d}");
    let e = m.bring(id, "1", "ana", while_it_arrives(json!([]))).await.unwrap_err();
    assert!(e.message.contains("Low level file operations") && e.message.contains("without starting it") && m.entry(200).is_err(), "{}", e.message);
    assert!(m.origin_view(id, "ana").await.unwrap()["machines"][0]["failed"].as_str().unwrap().contains("Low level"));
    s.state.closed.store(false, Ordering::Relaxed);
    assert_eq!(m.origin_machine(id, "1", "ana").await.unwrap()["meanwhile"], json!({ "can": true }));

    let room = |n: usize| serde_json::from_value::<Asked>(json!({ "machines": vec![json!({ "machine": "1", "start": true }); n] })).unwrap();
    let r = m.origin_room(id, "ana", room(2)).await.unwrap();
    assert!(r["fits"] == true && r["places"].as_array().unwrap().len() == 1 && r["places"][0]["needs"] == 128u64 << 20, "{r}");
    assert!(m.origin_room(id, "ana", room(0)).await.is_err() && m.origin_room(id, "ana", room(201)).await.is_err() && m.origin_room(id, "eva", room(1)).await.is_err());

    s.state.slow.store(400, Ordering::Relaxed);
    assert_eq!(m.bring(id, "1", "ana", while_it_arrives(keep.clone())).await.unwrap(), 200);
    let e = m.entry(200).unwrap();
    let vm = e.vm();
    assert_eq!(vm.mac(&vm.settings.networks[0]), "00:50:56:00:00:01", "it was asked to keep it");
    assert!(e.require_off().is_err(), "it runs");
    let again = m.bring(id, "1", "ana", NewBring { id: Some(201), ..while_it_arrives(keep) }).await.unwrap_err();
    assert!(again.message.contains("00:50:56:00:00:01"), "{}", again.message);
    assert!(e.require_arrived().unwrap_err().message.contains("arriving from localhost"));
    #[cfg(target_os = "linux")]
    {
        // It gets its identity when high availability asks what there is.
        m.ha_list();
        let (identity, soon) = (e.vm().identity.unwrap(), || crate::guard::now() + 60_000);
        let orders = [m.ha_extend(200, None, 1, soon()).await, m.ha_extend(200, Some(&identity), 2, soon()).await, m.ha_start(200, &identity, 3, soon()).await.map(|_| ())];
        assert!(orders.iter().all(|r| r.as_ref().is_err_and(|e| e.message.contains("arriving from localhost"))), "no other node reads what is there: {orders:?}");
        assert!(!e.ha.is_marked() && !e.ha.has_deadline() && e.require_off().is_err(), "it goes on as it was");
    }
    assert!(super::super::arrive::marked(&m.disk_file(&vm, 0).unwrap()).unwrap(), "nobody takes it for whole");
    // With the same session its disks are arriving.
    m.close_origin(id, "ana").await.unwrap();
    assert!(!s.state.asked.lock().unwrap().contains(&"Logout".to_string()));

    s.state.session.store(1, Ordering::Relaxed);
    until(m, 200, "it says that the session ended", |v| v.unwrap()["from"]["needs_session"] == true).await;
    let sign_in = |password: &str| m.reopen_arrival(200, NewSession { user: None, password: password.into(), fingerprint: None });
    assert!(sign_in("wrong").await.unwrap_err().message.contains("does not accept"));
    assert!(e.arriving_view().unwrap()["done"].as_u64().unwrap() < 1 << 30);
    // Its system asks for nothing, so only the copy stops. Whoever reads next does not know that it was not the drive.
    let began = Instant::now();
    while e.qmp("query-block-jobs", None).await.unwrap()[0]["io-status"] != "failed" {
        assert!(began.elapsed() < Duration::from_secs(60), "the copy does not stop");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    until(m, 200, "it is looked at", |v| v.is_some()).await;
    assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "running");
    assert_eq!(sign_in(PASSWORD).await.unwrap(), json!({}));
    s.state.slow.store(0, Ordering::Relaxed);
    until(m, 200, "all is here", |v| { assert!(v.is_none_or(|v| v["spoiled"] == false), "{v:?}"); v.is_none() }).await;
    assert!(!super::super::arrive::marked(&m.disk_file(&vm, 0).unwrap()).unwrap());
    m.stop(200).await.unwrap();
    let raw = lab.1.join("seen.raw");
    qemu::img(&m.tools, ["convert", "-f", "qcow2", "-O", "raw", m.disk_file(&vm, 0).unwrap().to_str().unwrap(), raw.to_str().unwrap()]).await.unwrap();
    let (seen, there) = (std::fs::read(&raw).unwrap(), flat());
    assert!(seen.len() == 1 << 30 && seen[..there.len()] == there[..] && seen[there.len()..].iter().all(|b| *b == 0));
    std::fs::remove_file(raw).unwrap();
    s.only_read();
    not_written(&lab.1);
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_of_one_that_ran_there_meanwhile_is_never_whole() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let s = Server::with(vec![], flat()).await;
    s.state.kib.store(64 << 10, Ordering::Relaxed);
    let v = m.open_origin(s.origin(Kind::Vsphere, "reader", PASSWORD, Some(&s.fingerprint)), "ana", true).await.unwrap();
    let id = v["id"].as_str().unwrap();
    s.state.slow.store(400, Ordering::Relaxed);
    m.bring(id, "1", "ana", while_it_arrives(json!([]))).await.unwrap();
    // It is off again when somebody looks.
    s.state.ran.store(true, Ordering::Relaxed);
    until(m, 200, "it is noticed", |v| v.unwrap()["from"]["broken"] == true).await;
    s.state.slow.store(0, Ordering::Relaxed);
    s.state.ran.store(false, Ordering::Relaxed);
    let e = m.entry(200).unwrap();
    for _ in 0..20 {
        let _ = m.tend(&e).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let seen = e.arriving_view().unwrap();
    assert!(seen["from"]["broken"] == true && seen["trouble"].as_str().unwrap().contains("turned on"), "{seen}");
    assert!(super::super::arrive::marked(&m.disk_file(&e.vm(), 0).unwrap()).unwrap());
    let refused = m.reopen_arrival(200, NewSession { user: None, password: PASSWORD.into(), fingerprint: None }).await.unwrap_err();
    assert!(refused.message.contains("will not arrive"), "{}", refused.message);
    m.stop(200).await.unwrap();
    m.delete(200).await.unwrap();
    s.only_read();
    lab.end().await;
}
