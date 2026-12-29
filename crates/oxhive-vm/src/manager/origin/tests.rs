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
}

struct Server {
    port: u16,
    fingerprint: String,
    state: Arc<Pretend>,
}

impl Server {
    async fn new(disk: Vec<u8>) -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let (cert, key) = (made.cert.der().clone(), rustls::pki_types::PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into()));
        let fingerprint = sha2::Sha256::digest(&cert).iter().map(|b| format!("{b:02x}")).collect();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert], key).unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let state = Arc::new(Pretend { disk, ..Default::default() });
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
            let good = a.starts_with("GET ") || ["POST /api2/json/access/ticket", "RetrieveServiceContent", "Login", "Logout", "CreateContainerView", "RetrievePropertiesEx", "ContinueRetrievePropertiesEx", "ExportVm", "HttpNfcLeaseProgress", "HttpNfcLeaseGetManifest", "HttpNfcLeaseComplete", "HttpNfcLeaseAbort"].contains(&a.as_str());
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
        if !["RetrieveServiceContent", "Login"].contains(&name) && cookie != "vmware_soap_session=\"abc\"" {
            return fault("NotAuthenticated");
        }
        let off = !self.on.load(Ordering::Relaxed);
        let prop = |name: &str, val: &str| format!("<propSet><name>{name}</name><val>{val}</val></propSet>");
        let sum = |b: &[u8]| sha1::Sha1::digest(b).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let inner = match name {
            "RetrieveServiceContent" => "<rootFolder type=\"Folder\">ha-folder-root</rootFolder><propertyCollector type=\"PropertyCollector\">ha-property-collector</propertyCollector><viewManager type=\"ViewManager\">ViewManager</viewManager><about><fullName>VMware ESXi 8.0.3 build-1</fullName><apiVersion>8.0.3.0</apiVersion><apiType>HostAgent</apiType></about><sessionManager type=\"SessionManager\">ha-sessionmgr</sessionManager>".into(),
            "Login" if text("userName") == "reader" && text("password") == PASSWORD => {
                let mut r = reply(200, envelope("<LoginResponse xmlns=\"urn:vim25\"><returnval><key>1</key></returnval></LoginResponse>"));
                r.headers_mut().insert("set-cookie", "vmware_soap_session=\"abc\"; Path=/; HttpOnly; Secure;".parse().unwrap());
                return r;
            }
            "Login" => return fault("InvalidLogin"),
            "CreateContainerView" => "session[1]view-1".into(),
            // What a real ESXi 7.0 answers to whoever speaks to it as to a 6.0 and asks for what came in the 6.5.
            "RetrievePropertiesEx" if action != "\"urn:vim25/6.5\"" && body.contains("config.keyId") => return fault("InvalidProperty"),
            "RetrievePropertiesEx" if text("obj") == "lease-1" => {
                let waits = self.waits.load(Ordering::Relaxed);
                self.waits.store(waits.saturating_sub(1), Ordering::Relaxed);
                let state = prop("state", if waits > 0 { "initializing" } else { "ready" });
                let info = "<leaseTimeout>300</leaseTimeout><deviceUrl><key>/1/ISO</key><url>https://*/nfc/1/no.iso</url><disk>false</disk></deviceUrl><deviceUrl><key>/1/VirtualDisk0</key><importKey>a</importKey><url>https://*:PORT/nfc/1/disk-0.vmdk</url><sslThumbprint></sslThumbprint><disk>true</disk></deviceUrl>";
                format!("<objects><obj type=\"HttpNfcLease\">lease-1</obj>{state}{}</objects>", if waits > 0 { String::new() } else { prop("info", &info.replace("PORT", &text("port"))) })
            }
            "RetrievePropertiesEx" | "ContinueRetrievePropertiesEx" => {
                let first = name == "RetrievePropertiesEx";
                let device = r#"<VirtualDevice xsi:type="VirtualDisk"><key>2000</key><deviceInfo><label>Hard disk 1</label></deviceInfo><backing xsi:type="VirtualDiskFlatVer2BackingInfo"><fileName>[ds] a/a.vmdk</fileName></backing><controllerKey>1000</controllerKey><unitNumber>0</unitNumber><capacityInKB>1048576</capacityInKB></VirtualDevice><VirtualDevice xsi:type="VirtualVmxnet3"><deviceInfo><summary>VM Network</summary></deviceInfo><macAddress>00:50:56:00:00:01</macAddress></VirtualDevice>"#;
                let (id, title, state) = if first { ("1", "Old server &amp; co", if off { "poweredOff" } else { "poweredOn" }) } else { ("2", "another", "poweredOn") };
                format!("{}<objects><obj type=\"VirtualMachine\">{id}</obj>{}{}{}{}{}<propSet><name>config.hardware.device</name><val xsi:type=\"ArrayOfVirtualDevice\">{device}</val></propSet></objects>", if first { "<token>1</token>" } else { "" },
                    prop("name", title), prop("runtime.powerState", state), prop("config.hardware.numCPU", "1"), prop("config.hardware.memoryMB", "256"), prop("config.guestId", "debian12_64Guest"))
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
            assert!(!text.contains("1111-2222") && !text.contains("not <really>"), "{}", f.path().display());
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
    let bring = |images: &[&str]| NewBring { id: Some(200), name: None, images: images.iter().map(|s| s.to_string()).collect(), locations: vec![], networks: None };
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
    let bring = || m.bring(id, "1", "ana", NewBring { id: Some(200), name: None, images: vec![], locations: vec![], networks: serde_json::from_value(json!([{ "card": 0, "keep_address": true, "mode": "user" }])).unwrap() });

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
    let again = m.bring(id, "1", "ana", NewBring { id: Some(201), name: None, images: vec![], locations: vec![], networks: serde_json::from_value(json!([{ "card": 0, "keep_address": true, "mode": "user" }])).unwrap() }).await.unwrap_err();
    assert!(again.message.contains("00:50:56:00:00:01") && m.entry(201).is_err(), "{}", again.message);
    let seen = m.origin_view(id, "ana").await.unwrap()["machines"][0].clone();
    assert!(seen["failed"].as_str().unwrap().contains("00:50:56:00:00:01") && seen["arriving"].is_null(), "{seen}");
    let room = |n: usize| serde_json::from_value::<Asked>(json!({ "machines": vec![json!({ "machine": "1" }); n] })).unwrap();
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
