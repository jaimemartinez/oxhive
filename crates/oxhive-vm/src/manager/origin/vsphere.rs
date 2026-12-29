//! ESXi and vCenter, by their SOAP API (vSphere Web Services). It asks for what there is, and for the
//! disks of a machine that is off with `ExportVm`, as OVF Tool does: the platform lends them to be read
//! and changes nothing. No snapshot is made and no machine is switched off.

use super::door::{Door, Trust, parse_address};
use super::{Card, Detail, Disk, Found, enough, tidy};
use crate::manager::backup::Busy;
use crate::model::Bus;
use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::http::{Method, StatusCode, header};
use roxmltree::{Document, Node};
use sha1::Digest;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use url::Url;

const MOST: usize = 64 << 20;
const MAX_PAGES: usize = 200;
/// It takes the disks back if it hears nothing for five minutes.
const BEAT: Duration = Duration::from_secs(20);
const READY: Duration = Duration::from_secs(120);
/// Between one look at the free space and the next.
const STEP: u64 = 64 << 20;

const WANTED: [&str; 10] = [
    "name", "runtime.powerState", "config.template", "config.guestId", "config.firmware",
    "config.hardware.numCPU", "config.hardware.memoryMB", "config.hardware.device", "snapshot", "summary.storage.committed",
];
/// Since 6.5. One property that a version does not know, and it answers none of them.
const SINCE_65: [&str; 2] = ["config.bootOptions.efiSecureBootEnabled", "config.keyId"];

/// Which version of the platform it is spoken to as. A later one answers what that one knew, and nothing newer.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Speech {
    V60,
    V65,
}

impl Speech {
    fn of(version: &str) -> Self {
        let mut n = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
        if (n.next(), n.next()) >= (Some(6), Some(5)) { Self::V65 } else { Self::V60 }
    }

    fn action(self) -> &'static str {
        match self {
            Self::V60 => "\"urn:vim25/6.0\"",
            Self::V65 => "\"urn:vim25/6.5\"",
        }
    }

    fn wanted(self) -> impl Iterator<Item = &'static str> {
        WANTED.into_iter().chain(SINCE_65.into_iter().filter(move |_| self == Self::V65))
    }
}

pub struct Session {
    cookie: String,
    collector: String,
    sessions: String,
    root: String,
    views: String,
    speech: Speech,
    here: bool,
}

fn esc(text: &str) -> String {
    // What XML cannot say is left out: a password with it would not be accepted there either.
    text.chars().filter(|c| !c.is_control()).fold(String::new(), |mut out, c| {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
        out
    })
}

fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    n.children().find(|c| c.tag_name().name() == name)
}

fn said(n: Node, name: &str) -> Option<String> {
    child(n, name).and_then(|c| c.text()).map(|t| t.trim().to_string())
}

/// The type that an element says it has, without its prefix.
fn kind<'a>(n: Node<'a, '_>) -> &'a str {
    let t = n.attributes().find(|a| a.name() == "type" && a.namespace().is_some()).map_or("", |a| a.value());
    t.rsplit(':').next().unwrap_or_default()
}

/// What a fault says: its name and its text.
fn fault(xml: &str) -> (String, String) {
    let Ok(doc) = Document::parse(xml) else { return Default::default() };
    let find = |name: &str| doc.descendants().find(|n| n.tag_name().name() == name);
    let name = find("detail").and_then(|d| d.first_element_child()).map(|n| n.tag_name().name().to_string());
    (name.unwrap_or_default(), tidy(find("faultstring").and_then(|n| n.text()).unwrap_or_default(), 200))
}

/// The property that a fault says it does not know.
fn unknown(xml: &str) -> String {
    let name = Document::parse(xml).ok().and_then(|d| said(d.descendants().find(|n| n.tag_name().name() == "detail")?.first_element_child()?, "name"));
    tidy(&name.unwrap_or_else(|| "it does not say what".into()), 80)
}

/// Without a cookie, before signing in.
async fn call(door: &Door, speech: Speech, cookie: &str, body: &str) -> Result<(String, Option<String>)> {
    let envelope = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><soapenv:Envelope xmlns:soapenv="http://schemas.xmlsoap.org/soap/envelope/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><soapenv:Body>{body}</soapenv:Body></soapenv:Envelope>"#
    );
    let action = header::HeaderName::from_static("soapaction");
    let mut headers = vec![(header::CONTENT_TYPE, "text/xml; charset=utf-8".to_string()), (action, speech.action().into())];
    if !cookie.is_empty() {
        headers.push((header::COOKIE, cookie.into()));
    }
    let r = door.ask(Method::POST, "/sdk", &headers, envelope, MOST).await?;
    let set = r.headers.get_all(header::SET_COOKIE).iter().filter_map(|c| c.to_str().ok()).filter_map(|c| c.split(';').next()).find(|c| c.starts_with("vmware_soap_session=")).map(str::to_string);
    let text = String::from_utf8(r.body).context("it does not answer like ESXi or vCenter")?;
    if r.status == StatusCode::OK {
        return Ok((text, set));
    }
    let (name, why) = fault(&text);
    match name.as_str() {
        "InvalidLoginFault" | "InvalidLogin" => bail!("{} does not accept that user and password", door.host),
        "NotAuthenticatedFault" | "NotAuthenticated" => bail!("the session with {} has ended: connect again", door.host),
        "NoPermissionFault" | "NoPermission" => bail!("that account has no permission for it in {}", door.host),
        "InvalidPowerStateFault" | "InvalidPowerState" => bail!("the machine is not off in {}", door.host),
        "InvalidPropertyFault" | "InvalidProperty" => bail!("{} does not know something that it was asked for: {}", door.host, unknown(&text)),
        "" => bail!("{} answers with error {}: is it ESXi or vCenter?", door.host, r.status.as_u16()),
        n => bail!("{} refuses it: {}", door.host, if why.is_empty() { tidy(n, 80) } else { why }),
    }
}

impl Session {
    pub async fn open(door: &Door, user: &str, password: &str, here: bool) -> Result<(Self, String)> {
        let (xml, _) = call(door, Speech::V60, "", r#"<RetrieveServiceContent xmlns="urn:vim25"><_this type="ServiceInstance">ServiceInstance</_this></RetrieveServiceContent>"#).await?;
        let (mut s, name) = content(&xml)?;
        s.here = here;
        let login = format!(r#"<Login xmlns="urn:vim25"><_this type="SessionManager">{}</_this><userName>{}</userName><password>{}</password></Login>"#, esc(&s.sessions), esc(user), esc(password));
        let (_, cookie) = call(door, s.speech, "", &login).await?;
        s.cookie = cookie.filter(|c| c.len() < 1024 && c.bytes().all(|b| b.is_ascii_graphic() || b == b' ')).context("it does not answer like ESXi or vCenter")?;
        Ok((s, name))
    }

    pub async fn close(&self, door: &Door) {
        let _ = self.call(door, &format!(r#"<Logout xmlns="urn:vim25"><_this type="SessionManager">{}</_this></Logout>"#, esc(&self.sessions))).await;
    }

    async fn call(&self, door: &Door, body: &str) -> Result<String> {
        Ok(call(door, self.speech, &self.cookie, body).await?.0)
    }

    pub async fn list(&self, door: &Door) -> Result<Vec<(Found, Detail)>> {
        // Something of this session only, which ends with it.
        let xml = self.call(door, &format!(
            r#"<CreateContainerView xmlns="urn:vim25"><_this type="ViewManager">{}</_this><container type="Folder">{}</container><type>VirtualMachine</type><recursive>true</recursive></CreateContainerView>"#,
            esc(&self.views), esc(&self.root)
        )).await?;
        let view = Document::parse(&xml)?.descendants().find(|n| n.tag_name().name() == "returnval").and_then(|n| n.text()).context("it does not answer like ESXi or vCenter")?.trim().to_string();
        let paths: String = self.speech.wanted().map(|p| format!("<pathSet>{p}</pathSet>")).collect();
        let mut body = format!(
            r#"<RetrievePropertiesEx xmlns="urn:vim25"><_this type="PropertyCollector">{0}</_this><specSet><propSet><type>VirtualMachine</type><all>false</all>{paths}</propSet><objectSet><obj type="ContainerView">{1}</obj><skip>true</skip><selectSet xsi:type="TraversalSpec"><name>all</name><type>ContainerView</type><path>view</path><skip>false</skip></selectSet></objectSet></specSet><options><maxObjects>100</maxObjects></options></RetrievePropertiesEx>"#,
            esc(&self.collector), esc(&view)
        );
        let mut out = vec![];
        for _ in 0..MAX_PAGES {
            let xml = self.call(door, &body).await?;
            let (more, token) = tokio::task::spawn_blocking(move || machines(&xml)).await??;
            out.extend(more);
            let Some(token) = token else { return Ok(out) };
            body = format!(r#"<ContinueRetrievePropertiesEx xmlns="urn:vim25"><_this type="PropertyCollector">{}</_this><token>{}</token></ContinueRetrievePropertiesEx>"#, esc(&self.collector), esc(&token));
        }
        bail!("{} has too many machines", door.host)
    }

    async fn property(&self, door: &Door, of: &str, id: &str, paths: &[&str]) -> Result<String> {
        let paths: String = paths.iter().map(|p| format!("<pathSet>{p}</pathSet>")).collect();
        self.call(door, &format!(
            r#"<RetrievePropertiesEx xmlns="urn:vim25"><_this type="PropertyCollector">{}</_this><specSet><propSet><type>{of}</type><all>false</all>{paths}</propSet><objectSet><obj type="{of}">{}</obj></objectSet></specSet><options/></RetrievePropertiesEx>"#,
            esc(&self.collector), esc(id)
        )).await
    }

    /// The disks of a machine that is off, one after the other, into `dir`.
    pub async fn fetch(&self, door: &Door, key: &str, disks: &[Disk], dir: &Path, busy: &Busy) -> Result<Vec<PathBuf>> {
        let xml = self.call(door, &format!(r#"<ExportVm xmlns="urn:vim25"><_this type="VirtualMachine">{}</_this></ExportVm>"#, esc(key))).await
            .context("its disks cannot be read. That needs the machine off, and the permission “vApp, Export” besides reading")?;
        let lease = Document::parse(&xml)?.descendants().find(|n| n.tag_name().name() == "returnval").and_then(|n| n.text()).context("it does not lend the disks")?.trim().to_string();
        let done = self.receive(door, &lease, disks, dir, busy).await;
        // It is given back in any case. If it cannot be told, it takes it back by itself.
        let end = if done.is_ok() { "HttpNfcLeaseComplete" } else { "HttpNfcLeaseAbort" };
        let _ = self.call(door, &format!(r#"<{end} xmlns="urn:vim25"><_this type="HttpNfcLease">{}</_this></{end}>"#, esc(&lease))).await;
        done
    }

    async fn receive(&self, door: &Door, lease: &str, disks: &[Disk], dir: &Path, busy: &Busy) -> Result<Vec<PathBuf>> {
        let began = Instant::now();
        let files = loop {
            ensure!(!busy.cancelled(), "Cancelled");
            let xml = self.property(door, "HttpNfcLease", lease, &["state", "info", "error"]).await?;
            match lent(&xml)? {
                Some(f) => break f,
                None => ensure!(began.elapsed() < READY, "{} does not get the disks ready", door.host),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        ensure!(files.len() == disks.len(), "{} gives {} disks, and the machine has {}", door.host, files.len(), disks.len());
        busy.total.store(disks.iter().filter_map(|d| d.size).fold(0, u64::saturating_add), Ordering::Relaxed);
        let mut beat = Beat { session: self, door, lease, at: Instant::now(), seen: 0 };
        let mut out = vec![];
        for (i, f) in files.iter().enumerate() {
            let to = dir.join(format!("arriving{i}"));
            let sum = self.download(door, f, &to, busy, &mut beat).await?;
            out.push((f.key.clone(), to, sum));
        }
        // It says the sums only afterwards, and not all versions do.
        let xml = self.call(door, &format!(r#"<HttpNfcLeaseGetManifest xmlns="urn:vim25"><_this type="HttpNfcLease">{}</_this></HttpNfcLeaseGetManifest>"#, esc(lease))).await.unwrap_or_default();
        let sums = manifest(&xml);
        for (key, _, sum) in &out {
            let told = sums.iter().find(|(k, _)| k == key).map(|(_, s)| s);
            ensure!(told.is_none_or(|t| t.eq_ignore_ascii_case(sum)), "a disk did not arrive as it was sent: try again");
        }
        Ok(out.into_iter().map(|(_, p, _)| p).collect())
    }

    async fn download(&self, door: &Door, f: &Lent, to: &Path, busy: &Busy, beat: &mut Beat<'_>) -> Result<String> {
        let url = Url::parse(&f.url.replacen("://*", &format!("://{}", door.host), 1)).context("it gives an address that cannot be used")?;
        ensure!(url.scheme() == "https", "it gives the disk without encryption");
        let (host, port) = parse_address(&format!("{}:{}", url.host_str().unwrap_or_default(), url.port_or_known_default().unwrap_or(443)), 443)?;
        // vCenter sends to the server that has the machine, and says which certificate it has.
        let other = if host == door.host { None } else { Some(Door::new(&host, port, Trust::Told(f.thumbprint.clone()), self.here).await?) };
        let headers = if other.is_none() { vec![(header::COOKIE, self.cookie.clone())] } else { vec![] };
        let target = url.query().map_or_else(|| url.path().to_string(), |q| format!("{}?{q}", url.path()));
        let mut s = other.as_ref().unwrap_or(door).send(Method::GET, &target, &headers, String::new()).await?;
        ensure!(s.status == StatusCode::OK, "{host} answers with error {} when asked for a disk", s.status.as_u16());
        let length: Option<u64> = s.headers.get(header::CONTENT_LENGTH).and_then(|l| l.to_str().ok()?.parse().ok());
        ensure!(length.is_some() || s.headers.contains_key(header::TRANSFER_ENCODING), "{host} does not say where the disk ends");
        let mut file = tokio::fs::File::options().write(true).create_new(true).open(to).await?;
        let (mut sum, mut got, mut looked) = (sha1::Sha1::new(), 0u64, u64::MAX);
        while let Some(b) = s.next().await? {
            ensure!(!busy.cancelled(), "Cancelled");
            if looked == u64::MAX || got - looked >= STEP {
                enough(to, STEP)?;
                looked = got;
            }
            sum.update(&b);
            file.write_all(&b).await?;
            got += b.len() as u64;
            busy.done.fetch_add(b.len() as u64, Ordering::Relaxed);
            beat.keep(busy).await;
        }
        ensure!(got > 0 && length.is_none_or(|l| l == got), "{host} cut the disk short");
        file.sync_all().await?;
        Ok(sum.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// So that it does not take the disks back halfway.
struct Beat<'a> {
    session: &'a Session,
    door: &'a Door,
    lease: &'a str,
    at: Instant,
    seen: u64,
}

impl Beat<'_> {
    async fn keep(&mut self, busy: &Busy) {
        if self.at.elapsed() < BEAT {
            return;
        }
        self.at = Instant::now();
        let (done, total) = (busy.done.load(Ordering::Relaxed), busy.total.load(Ordering::Relaxed).max(1));
        // It must not go back, nor say that it is whole.
        self.seen = self.seen.max(done.saturating_mul(100) / total).min(99);
        let _ = self.session.call(self.door, &format!(r#"<HttpNfcLeaseProgress xmlns="urn:vim25"><_this type="HttpNfcLease">{}</_this><percent>{}</percent></HttpNfcLeaseProgress>"#, esc(self.lease), self.seen)).await;
    }
}

fn content(xml: &str) -> Result<(Session, String)> {
    let doc = Document::parse(xml).context("it does not answer like ESXi or vCenter")?;
    let r = doc.descendants().find(|n| n.tag_name().name() == "returnval").context("it does not answer like ESXi or vCenter")?;
    let get = |name: &str| said(r, name).filter(|t| !t.is_empty() && t.len() < 200).with_context(|| format!("it does not answer like ESXi or vCenter: without {name}"));
    let about = child(r, "about").context("it does not answer like ESXi or vCenter")?;
    let session = Session { cookie: String::new(), collector: get("propertyCollector")?, sessions: get("sessionManager")?, root: get("rootFolder")?, views: get("viewManager")?, speech: Speech::of(&said(about, "apiVersion").unwrap_or_default()), here: false };
    Ok((session, tidy(&said(about, "fullName").unwrap_or("VMware".into()), 80)))
}

/// Those of one page, and what the next one is asked with.
type Batch = (Vec<(Found, Detail)>, Option<String>);

fn machines(xml: &str) -> Result<Batch> {
    let doc = Document::parse(xml).context("it does not answer like ESXi or vCenter")?;
    let Some(r) = doc.descendants().find(|n| n.tag_name().name() == "returnval") else { return Ok(Default::default()) };
    let objects = r.children().filter(|n| n.tag_name().name() == "objects");
    Ok((objects.filter_map(machine).collect(), said(r, "token")))
}

fn machine(o: Node) -> Option<(Found, Detail)> {
    let key = said(o, "obj").filter(|k| !k.is_empty() && k.len() < 200)?;
    let value = |name: &str| o.children().filter(|n| n.tag_name().name() == "propSet").find(|p| said(*p, "name").as_deref() == Some(name)).and_then(|p| child(p, "val"));
    let text = |name: &str| value(name).and_then(|v| v.text()).map(|t| t.trim().to_string());
    let state = text("runtime.powerState").unwrap_or_default();
    let mut d = Detail {
        cores: text("config.hardware.numCPU").and_then(|t| t.parse().ok()).unwrap_or(0),
        memory_mib: text("config.hardware.memoryMB").and_then(|t| t.parse().ok()).unwrap_or(0),
        used: text("summary.storage.committed").and_then(|t| t.parse().ok()),
        uefi: text("config.firmware").as_deref() == Some("efi"),
        secure_boot: text("config.bootOptions.efiSecureBootEnabled").as_deref() == Some("true"),
        windows: text("config.guestId").is_some_and(|g| g.to_ascii_lowercase().starts_with("win")),
        os: text("config.guestId").as_deref().and_then(crate::systems::called).map(|r| r.id.clone()),
        ..Default::default()
    };
    let mut why = None;
    if value("snapshot").is_some() {
        d.left.push("Its snapshots. Its disks come as they are now".into());
    }
    if value("config.keyId").is_some() {
        why = Some("It is encrypted there, and its disks would arrive like that");
    }
    let mut disks = vec![];
    for v in value("config.hardware.device").iter().flat_map(|v| v.children().filter(|n| n.is_element())) {
        let title = child(v, "deviceInfo").and_then(|i| said(i, "label")).map_or_else(|| "Without a name".into(), |t| tidy(&t, 60));
        match kind(v) {
            "VirtualDisk" => {
                let backing = child(v, "backing");
                let bytes = said(v, "capacityInBytes").and_then(|t| t.parse().ok()).or_else(|| said(v, "capacityInKB")?.parse::<u64>().ok()?.checked_mul(1024));
                if backing.is_some_and(|b| kind(b).contains("RawDiskMapping")) {
                    why = Some("One of its disks is a whole drive of the network (raw device mapping)");
                }
                let order = |name: &str| said(v, name).and_then(|t| t.parse::<i64>().ok()).unwrap_or(i64::MAX);
                disks.push(((order("controllerKey"), order("unitNumber")), Disk { name: title, size: bytes, bus: Bus::Sata, there: backing.and_then(|b| said(b, "fileName")).map(|f| tidy(&f, 120)) }));
            }
            k @ ("VirtualE1000" | "VirtualE1000e" | "VirtualVmxnet" | "VirtualVmxnet2" | "VirtualVmxnet3" | "VirtualPCNet32" | "VirtualSriovEthernetCard") => {
                let network = child(v, "deviceInfo").and_then(|i| said(i, "summary")).map(|t| tidy(&t, 80));
                d.cards.push((d.cards.len() as u32, Card { model: Some(tidy(&k.replace("Virtual", ""), 30)), address: said(v, "macAddress").map(|t| tidy(&t, 20)), network }));
            }
            "VirtualTPM" => d.tpm = true,
            "VirtualPCIPassthrough" => d.left.push(format!("A device of its server: {title}")),
            "VirtualUSB" => d.left.push(format!("A USB device: {title}")),
            "VirtualSerialPort" | "VirtualParallelPort" => d.left.push(title),
            _ => {}
        }
    }
    disks.sort_by_key(|(k, _)| *k);
    d.disks = disks.into_iter().map(|(_, d)| d).collect();
    d.fetch = why.is_none();
    d.give = true;
    if state != "poweredOff" {
        d.fetch = false;
        why = why.or(Some("It is not off, and its disks can only be read when it is. Nobody switches it off from here: shut it down there first"));
    }
    if text("config.template").as_deref() == Some("true") {
        d.left.push("That it is a template: here it is a machine".into());
    }
    if value("config.hardware.device").is_none() {
        (d.fetch, why) = (false, Some("The account may not see its definition"));
    }
    d.why_not = why.map(Into::into);
    let found = Found { key, name: tidy(&text("name").unwrap_or("Without a name".into()), 80), place: None, running: state != "poweredOff", cores: d.cores, memory_mib: d.memory_mib, why_not: None };
    Some((found, d))
}

struct Lent {
    key: String,
    url: String,
    thumbprint: String,
}

/// The disks, once they are ready.
fn lent(xml: &str) -> Result<Option<Vec<Lent>>> {
    let doc = Document::parse(xml).context("it does not answer like ESXi or vCenter")?;
    let sets: Vec<_> = doc.descendants().filter(|n| n.tag_name().name() == "propSet").collect();
    let value = |name: &str| sets.iter().find(|p| said(**p, "name").as_deref() == Some(name)).and_then(|p| child(*p, "val"));
    match value("state").and_then(|v| v.text()).map(str::trim) {
        Some("initializing") => return Ok(None),
        Some("ready") => {}
        _ => {
            let why = value("error").and_then(|e| said(e, "localizedMessage")).map(|t| tidy(&t, 200));
            return Err(anyhow!("it does not lend the disks{}", why.map(|w| format!(": {w}")).unwrap_or_default()));
        }
    }
    let info = value("info").context("it does not say where the disks are")?;
    let one = |n: Node| (said(n, "disk").as_deref() == Some("true")).then(|| Lent { key: said(n, "key").unwrap_or_default(), url: said(n, "url").unwrap_or_default(), thumbprint: said(n, "sslThumbprint").unwrap_or_default() });
    Ok(Some(info.children().filter(|n| n.tag_name().name() == "deviceUrl").filter_map(one).collect()))
}

fn manifest(xml: &str) -> Vec<(String, String)> {
    let Ok(doc) = Document::parse(xml) else { return vec![] };
    let of = |n: Node| Some((said(n, "key")?, said(n, "sha1").filter(|s| s.len() == 40)?));
    doc.descendants().filter(|n| n.tag_name().name() == "returnval").filter_map(of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_there_is_of_a_machine() {
        let one = r#"<e xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><returnval><token>1</token><objects><obj type="VirtualMachine">vm-1</obj>
            <propSet><name>name</name><val>web &lt;1&gt;</val></propSet><propSet><name>runtime.powerState</name><val>STATE</val></propSet>
            <propSet><name>config.hardware.numCPU</name><val>2</val></propSet><propSet><name>config.hardware.memoryMB</name><val>2048</val></propSet>
            <propSet><name>config.firmware</name><val>efi</val></propSet><propSet><name>config.guestId</name><val>windows9_64Guest</val></propSet>
            <propSet><name>config.hardware.device</name><val xsi:type="ArrayOfVirtualDevice">
              <VirtualDevice xsi:type="VirtualDisk"><deviceInfo><label>Hard disk 2</label></deviceInfo><backing xsi:type="BACKING"><fileName>[ds] a/a_1.vmdk</fileName></backing><controllerKey>1000</controllerKey><unitNumber>1</unitNumber><capacityInKB>1024</capacityInKB></VirtualDevice>
              <VirtualDevice xsi:type="VirtualDisk"><deviceInfo><label>Hard disk 1</label></deviceInfo><controllerKey>1000</controllerKey><unitNumber>0</unitNumber><capacityInKB>1</capacityInKB><capacityInBytes>4096</capacityInBytes></VirtualDevice>
              <VirtualDevice xsi:type="VirtualVmxnet3"><deviceInfo><summary>VM Network</summary></deviceInfo><macAddress>00:50:56:00:00:01</macAddress></VirtualDevice>
              <VirtualDevice xsi:type="VirtualTPM"/></val></propSet></objects><objects><obj></obj></objects></returnval></e>"#;
        let read = |state: &str, backing: &str| {
            let (mut l, token) = machines(&one.replace("STATE", state).replace("BACKING", backing)).unwrap();
            assert_eq!((l.len(), token.as_deref()), (1, Some("1")));
            l.remove(0)
        };
        let (f, d) = read("poweredOff", "VirtualDiskFlatVer2BackingInfo");
        assert_eq!((f.key.as_str(), f.name.as_str(), f.running), ("vm-1", "web <1>", false));
        assert_eq!((d.cores, d.memory_mib, d.uefi, d.tpm, d.windows, d.fetch), (2, 2048, true, true, true, true));
        assert_eq!(d.os.as_deref(), Some("windows-10"));
        assert_eq!(d.card(), Some(crate::model::CardModel::Vmxnet3), "its driver came with the tools of there, and Windows has none for VirtIO");
        assert_eq!(d.disks.iter().map(|d| (d.name.as_str(), d.size)).collect::<Vec<_>>(), [("Hard disk 1", Some(4096)), ("Hard disk 2", Some(1 << 20))]);
        let (_, d) = read("poweredOn", "VirtualDiskFlatVer2BackingInfo");
        assert!(!d.fetch && d.why_not.unwrap().contains("not off"));
        let (_, d) = read("suspended", "x");
        assert!(!d.fetch);
        let (_, d) = read("poweredOff", "VirtualDiskRawDiskMappingVer1BackingInfo");
        assert!(!d.fetch && d.why_not.unwrap().contains("raw"));
        assert!(machines("<a").is_err() && machines("<!DOCTYPE a [<!ENTITY b 'c'>]><a>&b;</a>").is_err());
    }

    #[test]
    fn each_version_is_asked_only_what_it_knows() {
        for (version, speech, many) in [("7.0.0.0", Speech::V65, 12), ("6.5", Speech::V65, 12), ("8.0.3.0", Speech::V65, 12), ("10.0", Speech::V65, 12), ("6.0", Speech::V60, 10), ("5.5", Speech::V60, 10), ("", Speech::V60, 10)] {
            assert_eq!((Speech::of(version), speech.wanted().count()), (speech, many), "{version}");
        }
        let said = "<e><faultstring></faultstring><detail><InvalidPropertyFault><name>config.keyId</name></InvalidPropertyFault></detail></e>";
        assert_eq!((fault(said).0.as_str(), unknown(said).as_str()), ("InvalidPropertyFault", "config.keyId"));
        assert_eq!(unknown("<a"), "it does not say what");
    }

    #[test]
    fn what_is_written_stays_in_its_place() {
        assert_eq!(esc("a</password><x y=\"&'\n"), "a&lt;/password&gt;&lt;x y=&quot;&amp;'");
        assert_eq!(fault("<e><faultstring>no</faultstring><detail><InvalidLoginFault/></detail></e>"), ("InvalidLoginFault".into(), "no".into()));
        assert!(lent("<e><propSet><name>state</name><val>initializing</val></propSet></e>").unwrap().is_none());
        assert!(lent("<e><propSet><name>state</name><val>error</val></propSet><propSet><name>error</name><val><localizedMessage>busy</localizedMessage></val></propSet></e>").err().unwrap().to_string().contains("busy"));
    }
}
