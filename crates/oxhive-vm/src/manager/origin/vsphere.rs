//! ESXi and vCenter, by their SOAP API (vSphere Web Services). It asks for what there is, and for the
//! disks of a machine that is off with `ExportVm`, as OVF Tool does: the platform lends them to be read
//! and changes nothing. No snapshot is made and no machine is switched off.

use super::door::{Door, Line, Trust, parse_address};
use super::far::{FarDisk, No, There, piece};
use super::{Card, Detail, Disk, Found, enough, tidy, url_part};
use crate::manager::backup::Busy;
use crate::model::Bus;
use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::http::{Method, StatusCode, header};
use roxmltree::{Document, Node};
use sha1::Digest;
use std::collections::BTreeMap;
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
/// How long a small file may take.
const PIECE: Duration = Duration::from_secs(30);

const WANTED: [&str; 11] = [
    "name", "runtime.powerState", "runtime.connectionState", "config.template", "config.guestId", "config.firmware",
    "config.hardware.numCPU", "config.hardware.memoryMB", "config.hardware.device", "snapshot", "summary.storage.committed",
];
/// Since 6.5. One property that a version does not know, and it answers none of them.
const SINCE_65: [&str; 2] = ["config.bootOptions.efiSecureBootEnabled", "config.keyId"];

/// Which version of the platform it is spoken to as. A later one answers what that one knew, and nothing newer: a device of a kind that came later is
/// told as the general one, without its name. The TPM came in 6.7, and the NVMe controller in 6.5. Of what is asked here nothing is newer.
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
enum Speech {
    V60,
    V65,
    V67,
}

impl Speech {
    fn of(version: &str) -> Self {
        let mut n = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
        match (n.next().unwrap_or(0), n.next().unwrap_or(0)) {
            v if v >= (6, 7) => Self::V67,
            v if v >= (6, 5) => Self::V65,
            _ => Self::V60,
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::V60 => "\"urn:vim25/6.0\"",
            Self::V65 => "\"urn:vim25/6.5\"",
            Self::V67 => "\"urn:vim25/6.7\"",
        }
    }

    fn wanted(self) -> impl Iterator<Item = &'static str> {
        WANTED.into_iter().chain(SINCE_65.into_iter().filter(move |_| self >= Self::V65))
    }
}

pub struct Session {
    cookie: String,
    collector: String,
    sessions: String,
    root: String,
    views: String,
    events: Option<String>,
    /// It is vCenter.
    many: bool,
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

/// The session is no longer good.
#[derive(Debug)]
pub struct Ended(String);

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the session with {} has ended: connect again", self.0)
    }
}

impl std::error::Error for Ended {}

/// It understood what it was asked, and does not do it.
#[derive(Debug)]
pub struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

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
    let no = |why: String| Err(Refused(why).into());
    // Before anything else is known of it. One that is older does not have to know the version that it is spoken to as.
    if r.status == StatusCode::INTERNAL_SERVER_ERROR && body.starts_with("<RetrieveServiceContent") {
        bail!("{} refuses the first question, which is asked as to a vSphere 6.0. Oxhive does not speak to older ones{}", door.host, if why.is_empty() { String::new() } else { format!(". It says: {why}") });
    }
    match name.as_str() {
        "InvalidLoginFault" | "InvalidLogin" => bail!("{} does not accept that user and password", door.host),
        "NotAuthenticatedFault" | "NotAuthenticated" => Err(Ended(door.host.clone()).into()),
        "NoPermissionFault" | "NoPermission" => no(format!("that account has no permission for it in {}", door.host)),
        "InvalidPowerStateFault" | "InvalidPowerState" => no(format!("the machine is not off in {}", door.host)),
        "" if r.status == StatusCode::SERVICE_UNAVAILABLE => bail!("{} cannot attend now. If it has just been turned on, it takes about a minute: try again", door.host),
        "InvalidPropertyFault" | "InvalidProperty" => bail!("{} does not know something that it was asked for: {}", door.host, unknown(&text)),
        "" => bail!("{} answers with error {}: is it ESXi or vCenter?", door.host, r.status.as_u16()),
        n => no(format!("{} refuses it: {}", door.host, if why.is_empty() { tidy(n, 80) } else { why })),
    }
}

/// How a machine is there.
pub struct Now {
    pub power: String,
    pub uuid: String,
    pub change: Option<String>,
}

/// What says that it has run, whatever starts it.
const RAN: [&str; 6] = ["VmStartingEvent", "VmPoweredOnEvent", "DrsVmPoweredOnEvent", "VmPoweringOnWithCustomizedDVPortEvent", "VmResumingEvent", "VmRestartedOnAlternateHostEvent"];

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

    /// From a session that is already open.
    pub async fn resume(door: &Door, cookie: &str, here: bool) -> Result<Self> {
        let (xml, _) = call(door, Speech::V60, cookie, r#"<RetrieveServiceContent xmlns="urn:vim25"><_this type="ServiceInstance">ServiceInstance</_this></RetrieveServiceContent>"#).await?;
        let (mut s, _) = content(&xml)?;
        (s.cookie, s.here) = (cookie.into(), here);
        Ok(s)
    }

    pub fn cookie(&self) -> &str {
        &self.cookie
    }

    pub async fn state(&self, door: &Door, key: &str) -> Result<Now> {
        let xml = self.property(door, "VirtualMachine", key, &["runtime.powerState", "config.instanceUuid", "config.uuid", "config.changeVersion"]).await?;
        let doc = Document::parse(&xml).context("it does not answer like ESXi or vCenter")?;
        let get = |name: &str| found(&doc, name).and_then(|v| v.text()).map(|t| tidy(t, 100)).filter(|t| !t.is_empty());
        Ok(Now {
            power: get("runtime.powerState").with_context(|| format!("{} does not say whether the machine is off", door.host))?,
            uuid: get("config.instanceUuid").or_else(|| get("config.uuid")).with_context(|| format!("{} does not say which machine it is", door.host))?,
            change: get("config.changeVersion"),
        })
    }

    /// The hour there: the clock of this node may be another.
    pub async fn time(&self, door: &Door) -> Result<String> {
        let xml = self.call(door, r#"<CurrentTime xmlns="urn:vim25"><_this type="ServiceInstance">ServiceInstance</_this></CurrentTime>"#).await?;
        let time = returned(&xml)?;
        ensure!(time.len() < 40 && time.contains('T') && time.bytes().all(|b| b.is_ascii_digit() || b"-:.TZ+".contains(&b)), "{} does not say the hour that it has", door.host);
        Ok(time)
    }

    /// When it was turned on, if it was after `since`.
    pub async fn ran_since(&self, door: &Door, key: &str, since: &str) -> Result<Option<String>> {
        let events = self.events.as_ref().ok_or_else(|| Refused(format!("{} does not say what happens to its machines", door.host)))?;
        let xml = self.call(door, &format!(
            r#"<QueryEvents xmlns="urn:vim25"><_this type="EventManager">{}</_this><filter><entity><entity type="VirtualMachine">{}</entity><recursion>self</recursion></entity><time><beginTime>{}</beginTime></time></filter></QueryEvents>"#,
            esc(events), esc(key), esc(since)
        )).await?;
        let doc = Document::parse(&xml).context("it does not answer like ESXi or vCenter")?;
        let ran = doc.descendants().find(|n| n.tag_name().name() == "returnval" && RAN.contains(&kind(*n)));
        Ok(ran.map(|n| tidy(&said(n, "createdTime").unwrap_or_default(), 40)))
    }

    /// `ExportVm`: while it lasts, the platform does not let anybody start the machine.
    pub async fn lend(&self, door: &Door, key: &str) -> Result<String> {
        returned(&self.call(door, &format!(r#"<ExportVm xmlns="urn:vim25"><_this type="VirtualMachine">{}</_this></ExportVm>"#, esc(key))).await?)
    }

    /// It takes it back by itself if it hears nothing.
    pub async fn beat(&self, door: &Door, lease: &str) -> Result<()> {
        self.call(door, &format!(r#"<HttpNfcLeaseProgress xmlns="urn:vim25"><_this type="HttpNfcLease">{}</_this><percent>1</percent></HttpNfcLeaseProgress>"#, esc(lease))).await.map(drop)
    }

    /// If it cannot be told, it takes it back by itself.
    pub async fn give_back(&self, door: &Door, lease: &str) {
        let end = "HttpNfcLeaseAbort";
        let _ = self.call(door, &format!(r#"<{end} xmlns="urn:vim25"><_this type="HttpNfcLease">{}</_this></{end}>"#, esc(lease))).await;
    }

    /// Whether it is lent already, or why it cannot be.
    pub async fn is_lent(&self, door: &Door, lease: &str) -> Result<bool> {
        Ok(lent(&self.property(door, "HttpNfcLease", lease, &["state", "info", "error"]).await?)?.is_some())
    }

    /// The path of the datacenter of a machine, as `/folder` asks for it. ESXi has only one, always with the same name.
    async fn datacenter(&self, door: &Door, key: &str) -> Result<String> {
        if !self.many {
            return Ok("ha-datacenter".into());
        }
        let (mut of, mut id, mut path) = ("VirtualMachine".to_string(), key.to_string(), None::<String>);
        for _ in 0..40 {
            let more = ["name", "parent", "parentVApp"];
            let xml = self.property(door, &of, &id, if of == "VirtualMachine" { &more } else { &more[..2] }).await?;
            let doc = Document::parse(&xml).context("it does not answer like ESXi or vCenter")?;
            let name = found(&doc, "name").and_then(|v| v.text()).unwrap_or_default().to_string();
            let up = found(&doc, "parent").or_else(|| found(&doc, "parentVApp"));
            let Some(up) = up.filter(|u| !kind_of(*u).is_empty()) else { break };
            match (&mut path, of.as_str()) {
                (Some(p), _) => *p = format!("{name}/{p}"),
                (None, "Datacenter") => path = Some(name),
                (None, _) => {}
            }
            (of, id) = (kind_of(up), up.text().unwrap_or_default().trim().to_string());
        }
        path.filter(|p| p.len() < 1000).with_context(|| format!("{} does not say in which datacenter the machine is", door.host))
    }

    /// Whether the disks of a machine that is off can be read by pieces, and where. Nothing changes there. `lend`: also tries whether
    /// it is lent meanwhile, which is not needed only to say whether it can be done.
    pub async fn far(&self, door: &Door, (account, fingerprint): (&str, Option<&str>), platform: &str, f: &Found, d: &Detail, lend: bool) -> Result<There> {
        ensure!(!d.disks.is_empty(), "it has no disks");
        let since = self.time(door).await?;
        let now = self.state(door, &f.key).await?;
        ensure!(now.power == "poweredOff", "it is not off");
        let center = self.datacenter(door, &f.key).await?;
        // Without the events, and without a mark that changes with it, nobody could tell that it was turned on.
        if let Err(e) = self.ran_since(door, &f.key, &since).await {
            ensure!(e.is::<Refused>() && now.change.is_some(), "it cannot be known whether somebody turns it on there meanwhile: {e:#}");
        }
        let mut line = door.line().await?;
        let mut disks = vec![];
        for disk in &d.disks {
            disks.push(self.far_disk(&mut line, &center, disk).await.with_context(|| disk.name.clone())?);
        }
        let mut there = There {
            host: door.host.clone(), port: door.port, fingerprint: fingerprint.map(Into::into), account: account.into(), platform: platform.into(), key: f.key.clone(), title: f.name.clone(), uuid: now.uuid, disks, since,
            change: now.change, broken: None, lend: false, here: self.here,
        };
        if lend && let Ok(lease) = self.lend(door, &f.key).await {
            let began = Instant::now();
            let ready = loop {
                match self.is_lent(door, &lease).await {
                    Ok(false) if began.elapsed() < READY / 4 => tokio::time::sleep(Duration::from_millis(500)).await,
                    r => break r.unwrap_or(false),
                }
            };
            // Lending it could close its files to everybody else, and that they can be read matters more.
            let first = &there.disks[0];
            let mut line = door.line().await?;
            there.lend = ready && piece(&mut line, &self.cookie, &first.target, first.size, 0, 512).await.is_ok();
            self.give_back(door, &lease).await;
        }
        Ok(there)
    }

    async fn far_disk(&self, line: &mut Line, center: &str, disk: &Disk) -> Result<FarDisk> {
        let file = disk.file.as_deref().ok_or_else(|| anyhow!("only a disk of one file, without snapshots, can be read by pieces"))?;
        let size = disk.size.filter(|s| *s > 0 && s % 512 == 0).context("its size is not known")?;
        let (store, path) = file.strip_prefix('[').and_then(|f| f.split_once("] ")).context("it does not say where its file is")?;
        let target = |path: &str| {
            let steps: Vec<_> = path.split('/').map(url_part).collect();
            format!("/folder/{}?dcPath={}&dsName={}", steps.join("/"), url_part(center), url_part(store))
        };
        ensure!(path.len() < 2000 && path.split('/').all(|p| !["", ".", ".."].contains(&p)), "it does not say where its file is");
        let cookie = [(header::COOKIE, self.cookie.clone())];
        // It is a page of text at most. What is not is a disk of another kind.
        let (status, _, body) = line.get(&target(path), &cookie, 64 << 10, PIECE).await.context("its description cannot be read")?;
        match status {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => bail!("the account may not read files of the datastore {}. It needs the permissions “Datastore, Browse datastore” and “Datastore, Low level file operations” there", tidy(store, 60)),
            s => bail!("the datastore {} answers with error {}", tidy(store, 60), s.as_u16()),
        }
        let data = extent(&String::from_utf8_lossy(&body), size)?;
        let target = target(&path.rsplit_once('/').map_or(data.clone(), |(dir, _)| format!("{dir}/{data}")));
        // Its first piece and its last one: it gives pieces, and it is as large as it says.
        let mut stamp = None;
        for at in [0, size - 512] {
            let (_, s) = piece(line, &self.cookie, &target, size, at, 512).await.map_err(|no| match no {
                No::Session => Ended("it".into()).into(),
                No::Permission => anyhow!("the account may not read files of the datastore {}. It needs the permission “Datastore, Low level file operations” there", tidy(store, 60)),
                No::Busy => anyhow!("it has too many requests now"),
                No::Other(why) => anyhow!(why),
                No::Failed(e) => e,
            })?;
            ensure!(stamp.as_ref().is_none_or(|x| *x == s), "it is changing now");
            stamp = Some(s);
        }
        Ok(FarDisk { target, size, stamp: stamp.unwrap_or_default() })
    }

    pub async fn list(&self, door: &Door) -> Result<Vec<(Found, Detail)>> {
        let mut all = self.all(door, "VirtualMachine", &self.speech.wanted().collect::<Vec<_>>(), machines).await?;
        if all.iter().any(|(_, d)| d.cards.iter().any(|(_, c)| c.port_group.is_some())) {
            // Only vCenter knows the names. Without them, or if the account may not see them, it is said what it is.
            let names: BTreeMap<_, _> = if self.many { self.all(door, "DistributedVirtualPortgroup", &["key", "name"], port_groups).await.unwrap_or_default().into_iter().collect() } else { BTreeMap::new() };
            for c in all.iter_mut().flat_map(|(_, d)| &mut d.cards).map(|(_, c)| c) {
                if let Some(name) = c.port_group.as_ref().and_then(|k| names.get(k)) {
                    (c.network, c.port_group) = (Some(name.clone()), None);
                }
            }
        }
        Ok(all)
    }

    /// Everything of a kind that the account sees, page by page.
    async fn all<T: Send + 'static>(&self, door: &Door, of: &str, paths: &[&str], read: fn(&str) -> Result<Batch<T>>) -> Result<Vec<T>> {
        // Something of this session only, which ends with it.
        let xml = self.call(door, &format!(
            r#"<CreateContainerView xmlns="urn:vim25"><_this type="ViewManager">{}</_this><container type="Folder">{}</container><type>{of}</type><recursive>true</recursive></CreateContainerView>"#,
            esc(&self.views), esc(&self.root)
        )).await?;
        let view = Document::parse(&xml)?.descendants().find(|n| n.tag_name().name() == "returnval").and_then(|n| n.text()).context("it does not answer like ESXi or vCenter")?.trim().to_string();
        let paths: String = paths.iter().map(|p| format!("<pathSet>{p}</pathSet>")).collect();
        let mut body = format!(
            r#"<RetrievePropertiesEx xmlns="urn:vim25"><_this type="PropertyCollector">{0}</_this><specSet><propSet><type>{of}</type><all>false</all>{paths}</propSet><objectSet><obj type="ContainerView">{1}</obj><skip>true</skip><selectSet xsi:type="TraversalSpec"><name>all</name><type>ContainerView</type><path>view</path><skip>false</skip></selectSet></objectSet></specSet><options><maxObjects>100</maxObjects></options></RetrievePropertiesEx>"#,
            esc(&self.collector), esc(&view)
        );
        let mut out = vec![];
        for _ in 0..MAX_PAGES {
            let xml = self.call(door, &body).await?;
            let (more, token) = tokio::task::spawn_blocking(move || read(&xml)).await??;
            out.extend(more);
            let Some(token) = token else { return Ok(out) };
            body = format!(r#"<ContinueRetrievePropertiesEx xmlns="urn:vim25"><_this type="PropertyCollector">{}</_this><token>{}</token></ContinueRetrievePropertiesEx>"#, esc(&self.collector), esc(&token));
        }
        bail!("{} has more machines or networks than can be read", door.host)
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

/// The value of a property, wherever it is.
fn found<'a, 'b>(doc: &'a Document<'b>, name: &str) -> Option<Node<'a, 'b>> {
    doc.descendants().filter(|n| n.tag_name().name() == "propSet").find(|p| said(*p, "name").as_deref() == Some(name)).and_then(|p| child(p, "val"))
}

/// What something is that is named by its number: its type has no prefix, unlike that of the rest.
fn kind_of(n: Node) -> String {
    n.attributes().find(|a| a.name() == "type" && a.namespace().is_none()).map(|a| a.value().to_string()).filter(|t| t.len() < 60 && t.bytes().all(|b| b.is_ascii_alphanumeric())).unwrap_or_default()
}

fn returned(xml: &str) -> Result<String> {
    let doc = Document::parse(xml).context("it does not answer like ESXi or vCenter")?;
    Ok(doc.descendants().find(|n| n.tag_name().name() == "returnval").and_then(|n| n.text()).context("it does not answer like ESXi or vCenter")?.trim().to_string())
}

/// The file with the data of a disk, from its description: only one, whole, that depends on no other.
fn extent(text: &str, size: u64) -> Result<String> {
    ensure!(text.starts_with("# Disk DescriptorFile") && !text.contains('\0'), "its file is not the description of a disk");
    let value = |key: &str| text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim().eq_ignore_ascii_case(key)).map(|(_, v)| v.trim().trim_matches('"').to_ascii_lowercase());
    ensure!(value("parentCID").is_none_or(|p| p == "ffffffff") && value("parentFileNameHint").is_none(), "it depends on another disk, as with a snapshot. Without snapshots there it can be read by pieces");
    let all: Vec<_> = text.lines().map(str::trim).filter(|l| ["RW ", "RDONLY ", "NOACCESS "].iter().any(|k| l.starts_with(k))).collect();
    let [one] = all[..] else { bail!("it is in several files, and only one of a single file can be read by pieces") };
    let (head, rest) = one.split_once('"').context("it does not say which file has its data")?;
    let (name, rest) = rest.split_once('"').context("it does not say which file has its data")?;
    let head: Vec<_> = head.split_whitespace().collect();
    let [access, sectors, kind] = head[..] else { bail!("it does not say which file has its data") };
    ensure!(access == "RW" && ["VMFS", "FLAT"].contains(&kind) && ["", "0"].contains(&rest.trim()), "it is of a kind ({}) that cannot be read by pieces", tidy(kind, 20));
    ensure!(sectors.parse::<u64>().ok().and_then(|s| s.checked_mul(512)) == Some(size), "its description says another size");
    ensure!(!name.is_empty() && name.len() < 300 && !name.contains(['/', '\\']) && ![".", ".."].contains(&name) && !name.chars().any(char::is_control), "its data is not beside it, as in vSAN, and cannot be read by pieces");
    Ok(name.into())
}

fn content(xml: &str) -> Result<(Session, String)> {
    let doc = Document::parse(xml).context("it does not answer like ESXi or vCenter")?;
    let r = doc.descendants().find(|n| n.tag_name().name() == "returnval").context("it does not answer like ESXi or vCenter")?;
    let get = |name: &str| said(r, name).filter(|t| !t.is_empty() && t.len() < 200).with_context(|| format!("it does not answer like ESXi or vCenter: without {name}"));
    let about = child(r, "about").context("it does not answer like ESXi or vCenter")?;
    // An ESXi alone says HostAgent, and vCenter says VirtualCenter.
    let many = said(about, "apiType").as_deref() == Some("VirtualCenter");
    let events = said(r, "eventManager").filter(|t| !t.is_empty() && t.len() < 200);
    let speech = Speech::of(&said(about, "apiVersion").unwrap_or_default());
    let session = Session { many, events, speech, cookie: String::new(), collector: get("propertyCollector")?, sessions: get("sessionManager")?, root: get("rootFolder")?, views: get("viewManager")?, here: false };
    Ok((session, tidy(&said(about, "fullName").unwrap_or("VMware".into()), 80)))
}

/// Those of one page, and what the next one is asked with.
type Batch<T> = (Vec<T>, Option<String>);

fn port_groups(xml: &str) -> Result<Batch<(String, String)>> {
    pages(xml, |o| {
        let value = |name: &str| o.children().filter(|n| n.tag_name().name() == "propSet").find(|p| said(*p, "name").as_deref() == Some(name)).and_then(|p| said(p, "val"));
        Some((tidy(&value("key")?, 80), tidy(&value("name")?, 80)))
    })
}

fn machines(xml: &str) -> Result<Batch<(Found, Detail)>> {
    pages(xml, machine)
}

fn pages<T>(xml: &str, one: fn(Node) -> Option<T>) -> Result<Batch<T>> {
    let doc = Document::parse(xml).context("it does not answer like ESXi or vCenter")?;
    let Some(r) = doc.descendants().find(|n| n.tag_name().name() == "returnval") else { return Ok(Default::default()) };
    let objects = r.children().filter(|n| n.tag_name().name() == "objects");
    Ok((objects.filter_map(one).collect(), said(r, "token")))
}

fn machine(o: Node) -> Option<(Found, Detail)> {
    let key = said(o, "obj").filter(|k| !k.is_empty() && k.len() < 200)?;
    let value = |name: &str| o.children().filter(|n| n.tag_name().name() == "propSet").find(|p| said(*p, "name").as_deref() == Some(name)).and_then(|p| child(p, "val"));
    let text = |name: &str| value(name).and_then(|v| v.text()).map(|t| t.trim().to_string());
    let state = text("runtime.powerState").unwrap_or_default();
    let mut d = Detail {
        cores: text("config.hardware.numCPU").and_then(|t| t.parse().ok()).unwrap_or(0),
        memory_mib: text("config.hardware.memoryMB").and_then(|t| t.parse().ok()).unwrap_or(0),
        uefi: text("config.firmware").as_deref() == Some("efi"),
        secure_boot: text("config.bootOptions.efiSecureBootEnabled").as_deref() == Some("true"),
        windows: text("config.guestId").is_some_and(|g| g.to_ascii_lowercase().starts_with("win")),
        used: text("summary.storage.committed").and_then(|t| t.parse().ok()),
        os: text("config.guestId").as_deref().and_then(crate::systems::called).map(|r| r.id.clone()),
        ..Default::default()
    };
    // Whether its server can reach it. Without its storage it says little more than a name.
    let reach = text("runtime.connectionState").unwrap_or_default();
    let (mut why, lost) = match reach.as_str() {
        "inaccessible" | "invalid" => (Some("Its server there cannot read it: its storage may be missing or damaged"), true),
        "orphaned" => (Some("Its server there does not have it any more"), true),
        "disconnected" => (Some("Its server there is not connected"), false),
        _ => (None, false),
    };
    if value("snapshot").is_some() {
        d.left.push("Its snapshots. Its disks come as they are now".into());
    }
    if value("config.keyId").is_some() {
        why = Some("It is encrypted there, and its disks would arrive like that");
    }
    let devices = || value("config.hardware.device").into_iter().flat_map(|v| v.children().filter(|n| n.is_element()));
    // They are in the same list as the disks, which name them by their number.
    let controllers: Vec<_> = devices().filter(|v| kind(*v).ends_with("Controller")).filter_map(|v| Some((said(v, "key")?, tidy(kind(v), 40)))).collect();
    let mut disks = vec![];
    for v in devices() {
        let title = child(v, "deviceInfo").and_then(|i| said(i, "label")).map_or_else(|| "Without a name".into(), |t| tidy(&t, 60));
        match kind(v) {
            "VirtualDisk" => {
                let backing = child(v, "backing");
                let bytes = said(v, "capacityInBytes").and_then(|t| t.parse().ok()).or_else(|| said(v, "capacityInKB")?.parse::<u64>().ok()?.checked_mul(1024));
                if backing.is_some_and(|b| kind(b).contains("RawDiskMapping")) {
                    why = Some("One of its disks is a whole drive of the network (raw device mapping)");
                }
                let was = said(v, "controllerKey").and_then(|k| controllers.iter().find(|c| c.0 == k)).map(|c| c.1.clone()).unwrap_or_default();
                let whole = backing.is_some_and(|b| kind(b) == "VirtualDiskFlatVer2BackingInfo" && child(b, "parent").is_none() && child(b, "keyId").is_none() && said(b, "split").as_deref() != Some("true"));
                let file = backing.filter(|_| whole).and_then(|b| said(b, "fileName"));
                let order = |name: &str| said(v, name).and_then(|t| t.parse::<i64>().ok()).unwrap_or(i64::MAX);
                disks.push(((order("controllerKey"), order("unitNumber")), Disk { name: title, size: bytes, bus: Bus::Sata, was, file, there: backing.and_then(|b| said(b, "fileName")).map(|f| tidy(&f, 120)) }));
            }
            // Only the cards have it, also those of a kind that is not known here.
            k if child(v, "macAddress").is_some() => {
                let k = if k == "VirtualVmxnet3Vrdma" { "VirtualVmxnet3" } else { k };
                let mut network = child(v, "deviceInfo").and_then(|i| said(i, "summary")).map(|t| tidy(&t, 80));
                // Of these it says the number of the switch, which nobody knows by heart.
                let far = child(v, "backing").filter(|b| kind(*b) == "VirtualEthernetCardDistributedVirtualPortBackingInfo");
                if far.is_some() {
                    network = Some("A distributed switch of its vCenter".into());
                }
                let port_group = far.and_then(|b| child(b, "port")).and_then(|p| said(p, "portgroupKey")).map(|t| tidy(&t, 80));
                d.cards.push((d.cards.len() as u32, Card { model: Some(tidy(&k.replace("Virtual", ""), 30)), address: said(v, "macAddress").map(|t| tidy(&t, 20)), network, port_group }));
            }
            "VirtualTPM" => d.tpm = true,
            "VirtualNVDIMM" => d.left.push(format!("A memory that keeps what it has (NVDIMM), with what is in it: {title}")),
            // Of a kind that came later than the version that it is spoken to as.
            "VirtualDevice" | "VirtualController" => d.left.push(format!("A device of a kind that is not known here: {title}")),
            "VirtualPCIPassthrough" => d.left.push(format!("A device of its server: {title}")),
            "VirtualUSB" => d.left.push(format!("A USB device: {title}")),
            "VirtualSerialPort" | "VirtualParallelPort" => d.left.push(title),
            _ => {}
        }
    }
    disks.sort_by_key(|(k, _)| *k);
    d.disks = disks.into_iter().map(|(_, d)| d).collect();
    d.settle_buses();
    d.fetch = why.is_none();
    d.give = true;
    if state != "poweredOff" {
        d.fetch = false;
        why = why.or(Some("It is not off, and its disks can only be read when it is. Nobody switches it off from here: shut it down there first"));
    }
    if text("config.template").as_deref() == Some("true") {
        d.left.push("That it is a template: here it is a machine".into());
    }
    let unread = value("config.hardware.device").is_none();
    if unread {
        why = if lost { why } else { Some("The account may not see its definition") };
    }
    if lost || unread {
        (d.fetch, d.give) = (false, false);
    }
    d.why_not = why.map(Into::into);
    let name = tidy(&text("name").unwrap_or("Without a name".into()), 80);
    let note = name.starts_with("vCLS-").then(|| "By its name, vCenter made it for itself: do not bring it, its system only starts in VMware".into());
    let found = Found { key, name, note, place: None, running: state != "poweredOff", cores: (!unread).then_some(d.cores), memory_mib: (!unread).then_some(d.memory_mib), why_not: d.why_not.clone().filter(|_| lost || unread) };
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
              <VirtualDevice xsi:type="ParaVirtualSCSIController"><key>1000</key></VirtualDevice><VirtualDevice xsi:type="VirtualAHCIController"><key>15000</key></VirtualDevice>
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
        assert_eq!(d.buses(), [Bus::Sata, Bus::Pvscsi], "UEFI does not start from the first one");
        let said = d.changes().join("\n");
        assert!(said.contains("Some of its disks keep") && said.contains("Some of its disks will be SATA, because the firmware here (UEFI)"), "{said}");
        for (there, bus) in [("ParaVirtualSCSIController", Bus::Pvscsi), ("VirtualLsiLogicSASController", Bus::Sata), ("VirtualLsiLogicController", Bus::Sata), ("VirtualNVMEController", Bus::Sata), ("VirtualAHCIController", Bus::Sata)] {
            let d = machines(&one.replace("ParaVirtualSCSIController", there).replace("<val>efi</val>", "<val>bios</val>")).unwrap().0.remove(0).1;
            let said = d.changes().join("\n");
            assert_eq!((d.buses(), said.contains("will be SATA"), said.contains("keep the controller")), (vec![bus; 2], bus == Bus::Sata && !there.contains("AHCI"), bus.is_scsi()), "{there}: {said}");
        }
        let (_, d) = read("poweredOn", "VirtualDiskFlatVer2BackingInfo");
        assert!(!d.fetch && d.why_not.unwrap().contains("not off"));
        let (_, d) = read("suspended", "x");
        assert!(!d.fetch);
        let (_, d) = read("poweredOff", "VirtualDiskRawDiskMappingVer1BackingInfo");
        assert!(!d.fetch && d.why_not.unwrap().contains("raw"));
        for (state, device, why, unread, listed) in [("connected", true, None, false, false), ("inaccessible", false, Some("storage"), true, true), ("invalid", true, Some("storage"), false, true), ("orphaned", false, Some("any more"), true, true), ("disconnected", true, Some("not connected"), false, false), ("connected", false, Some("may not see"), true, true)] {
            let device = if device { "<propSet><name>config.hardware.numCPU</name><val>2</val></propSet><propSet><name>config.hardware.device</name><val/></propSet>" } else { "" };
            let (f, d) = machines(&format!("<a><returnval><objects><obj>1</obj><propSet><name>name</name><val>/vmfs/volumes/vsan:1/a.vmx</val></propSet><propSet><name>runtime.powerState</name><val>poweredOff</val></propSet><propSet><name>runtime.connectionState</name><val>{state}</val></propSet>{device}</objects></returnval></a>")).unwrap().0.remove(0);
            assert!(d.why_not.is_some() == why.is_some() && why.is_none_or(|w| d.why_not.as_ref().unwrap().contains(w)), "{state}: {:?}", d.why_not);
            assert_eq!((f.cores, f.why_not.is_some(), d.fetch, d.give), (if unread { None } else { Some(2) }, listed, why.is_none(), !listed), "{state}");
        }
        let note = |name: &str| machines(&format!("<a><returnval><objects><obj>1</obj><propSet><name>name</name><val>{name}</val></propSet></objects></returnval></a>")).unwrap().0.remove(0).0.note;
        assert!(note("vCLS-4207").is_some() && note("web-vCLS-1").is_none());
        assert!(machines("<a").is_err() && machines("<!DOCTYPE a [<!ENTITY b 'c'>]><a>&b;</a>").is_err());
    }

    #[test]
    fn only_a_disk_of_one_whole_file_is_read_by_pieces() {
        let good = "# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\ncreateType=\"vmfs\"\n\n# Extent description\nRW 2048 VMFS \"a b-flat.vmdk\"\n\nddb.adapterType = \"lsilogic\"\n";
        assert_eq!(extent(good, 1 << 20).unwrap(), "a b-flat.vmdk");
        assert_eq!(extent(&good.replace("VMFS \"a b-flat.vmdk\"", "FLAT \"a-flat.vmdk\" 0"), 1 << 20).unwrap(), "a-flat.vmdk");
        for (from, to, why) in [
            ("parentCID=ffffffff", "parentCID=12345678", "snapshot"), ("CID=fffffffe", "parentFileNameHint=\"b.vmdk\"", "snapshot"), ("RW 2048 VMFS ", "RW 2048 SESPARSE ", "of a kind (SESPARSE)"), ("RW 2048", "RW 2049", "another size"),
            ("a b-flat.vmdk", "vsan://1/2", "vSAN"), ("a b-flat.vmdk", "../b.vmdk", "vSAN"), ("a b-flat.vmdk", "..", "vSAN"), ("RW 2048 VMFS \"a b-flat.vmdk\"", "", "several"), ("RW 2048", "RW 1024 VMFS \"x\"\nRW 1024", "several"),
            ("FLAT", "FLAT", ""), ("# Disk", "KDMV", "not the description"), ("a b-flat.vmdk\"", "a", "which file"), ("RW 2048 ", "RW ", "which file"),
        ] {
            let Err(e) = extent(&good.replace(from, to), 1 << 20) else { assert!(why.is_empty(), "{from} {to}"); continue };
            assert!(!why.is_empty() && e.to_string().contains(why), "{to}: {e}");
        }
    }

    #[test]
    fn each_version_is_asked_only_what_it_knows() {
        for (version, speech, many) in [("6.7", Speech::V67, 13), ("6.7.3", Speech::V67, 13), ("7.0.0.0", Speech::V67, 13), ("8.0.3.0", Speech::V67, 13), ("10.0", Speech::V67, 13), ("6.5", Speech::V65, 13), ("6.0", Speech::V60, 11), ("5.5", Speech::V60, 11), ("", Speech::V60, 11)] {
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
