// Spec: docs/engine-specs/command-line.md
// From: net/net.c
// From: net/tap.c
// From: net/socket.c
//
// Release 10.0.16 of QEMU: which options of `-netdev` go together, what is said of those that do not, and the addresses of the cards that have none of their own.
//
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2009 Red Hat, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What the cards of the machine are joined to: `-netdev`, `netdev_add`, and which card each one is of.
use crate::announce::{Announces, Times, whereabouts};
use crate::chars::{addresses, given, plain};
use crate::engine::Engine;
use crate::heard::{Heard, What};
use crate::line::Values;
use crate::things;
use oxhive_blocks::options::is_identifier;
use oxhive_engine_base::{Kind, Machine, Memory, Opt, Options, Slot};
use oxhive_engine_net::socket::{Address, Dgram, Stream};
use oxhive_engine_net::tap::Tap;
use oxhive_engine_net::{Cable, Far, Net, Port, Turn, script};
use oxhive_engine_talk::json::{Json, Object, nothing, object, text, whole, yes};
use oxhive_engine_talk::keys;
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use rustix::net::SocketType;
use rustix::net::sockopt::socket_type;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

const UP: &str = "/etc/qemu-ifup";
const DOWN: &str = "/etc/qemu-ifdown";
const HELPER: &str = "/usr/lib/qemu/qemu-bridge-helper";
const BRIDGE: &str = "br0";
/// The first address of a card that has none of its own, and how many there are after it.
const FIRST: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
const MOST_QUEUES: usize = 1024;

/// The script that takes a tap out of its place, once it is not used.
struct Down {
    script: String,
    tap: String,
}
impl Drop for Down {
    fn drop(&mut self) {
        if let Err(e) = script::run(&self.script, &self.tap) {
            eprintln!("{e}");
        }
    }
}

/// What is outside, one net for each of its queues.
struct Back {
    id: String,
    kind: String,
    nets: Vec<Arc<Net>>,
    /// Its own ends. A port of a hub has none.
    far: Vec<Port>,
    /// The hub that it is a port of.
    hub: Option<i32>,
    /// A card has it, or a hub.
    taken: bool,
    down: Option<Down>,
}
struct Card {
    name: String,
    of: Option<String>,
    nets: Vec<Arc<Net>>,
    ports: Vec<Port>,
    /// The same, for whoever sees the memory change, who has it no longer than this.
    _tells: Arc<OnceLock<Vec<Port>>>,
    /// Its name and what it is, for `info network`.
    said: (String, String),
    /// To say where it is: its address, and the card itself with the line by which one of virtio is told to do it.
    own: [u8; 6],
    card: (Weak<Machine>, Weak<Slot>, Option<u16>),
}

/// `-nic`: a card and its outside in one.
pub struct Nic {
    back: Object,
    model: Option<String>,
    mac: Option<String>,
}
impl Nic {
    /// `n`: how many there were before.
    pub fn read(value: &str, n: usize) -> Result<Nic, String> {
        let mut v = Values::of(value, Some("type"));
        let mut take = |key: &str| {
            let its = v.get(key).map(String::from);
            v.0.retain(|(k, _)| k != key);
            its
        };
        let (kind, model, mac, id) = (take("type"), take("model"), take("mac"), take("id"));
        if id.as_deref().is_some_and(|id| !is_identifier(id)) {
            return Err("Parameter 'id' expects an identifier".into());
        }
        // One without a name has one that nobody can give.
        let own = [("type", kind.unwrap_or("user".into())), ("id", id.unwrap_or_else(|| format!("#net{n:03}")))].map(|(k, v)| (k.to_string(), v));
        let all: Vec<String> = own.iter().chain(&v.0).map(|(k, v)| format!("{k}={}", v.replace(',', ",,"))).collect();
        Ok(Nic { back: read(&all.join(","))?, model, mac })
    }
    /// Makes its outside, and says what card it wants: `usual` if it did not say which.
    pub fn open(self, nets: &Nets, heard: &Heard, usual: &str) -> Result<Values, String> {
        nets.put(&self.back, heard)?;
        let model = self.model.as_deref().map_or(usual, |m| if m == "virtio" { "virtio-net-pci" } else { m });
        let own = [("driver", Some(model.to_string())), ("netdev", Some(text(&self.back, "id").to_string())), ("mac", self.mac)];
        Ok(Values(own.into_iter().filter_map(|(k, v)| Some((k.to_string(), v?))).collect()))
    }
}

#[derive(Default)]
pub struct Inner {
    backs: Vec<Back>,
    cards: Vec<Card>,
    hubs: Vec<(i32, Arc<Net>)>,
    addresses: Vec<[u8; 6]>,
    /// The name of each filter, whose it is, and its number.
    filters: Vec<(String, String, u64)>,
    going: bool,
    announces: Announces,
}

#[derive(Default)]
pub struct Nets(Arc<Mutex<Inner>>);

/// Whether a kind of device is a card: it has an address.
pub fn is_card(kind: &Kind) -> bool {
    has(kind.options, "mac")
}
fn has(options: &[Opt], name: &str) -> bool {
    options.iter().any(|o| o.name == name)
}

fn address_of(text: &str) -> Option<[u8; 6]> {
    let numbers: Vec<u8> = text.split([':', '-']).filter_map(|p| u8::from_str_radix(p, 16).ok()).collect();
    numbers.try_into().ok()
}

/// `-netdev`, as the order that does the same takes it.
pub fn read(value: &str) -> Result<Object, String> {
    keys::option(value, Some("type"), &orders::NETDEV_ADD[0].takes).map_err(|f| f.text)
}

impl Inner {
    fn net(&mut self) -> Result<Arc<Net>, String> {
        // Each one its own: what comes by one card does not wait for another.
        let net = Net::new(&Turn::new().map_err(|e| e.to_string())?);
        net.hold(!self.going);
        Ok(net)
    }
    fn hub(&mut self, id: i32) -> Result<Arc<Net>, String> {
        if let Some((_, net)) = self.hubs.iter().find(|h| h.0 == id) {
            return Ok(net.clone());
        }
        let net = self.net()?;
        self.hubs.push((id, net.clone()));
        Ok(net)
    }
    fn all(&self) -> impl Iterator<Item = &Arc<Net>> {
        self.backs.iter().flat_map(|b| &b.nets).chain(self.hubs.iter().map(|h| &h.1))
    }
}

impl Nets {
    /// For whoever is not to keep them.
    pub fn weak(&self) -> Weak<Mutex<Inner>> {
        Arc::downgrade(&self.0)
    }
    pub fn of(inner: Arc<Mutex<Inner>>) -> Nets {
        Nets(inner)
    }
    /// Says to the networks where the cards are, once.
    pub fn say_where(&self, who: Option<&[String]>) {
        let inner = self.inner();
        let which: Vec<_> = inner.cards.iter().filter(|c| who.is_none_or(|w| w.contains(&c.said.0))).map(|c| (c.own, c.card.clone(), c.ports.first().cloned())).collect();
        drop(inner);
        for (own, (machine, card, line), port) in which {
            match (machine.upgrade(), card.upgrade(), line) {
                // It knows the address that its guest gave it, and asks the guest to say it too.
                (Some(m), Some(card), Some(line)) => {
                    m.message(&card, line, 0, 1);
                }
                _ => port.iter().for_each(|p| p.say(&whereabouts(own))),
            }
        }
    }
    pub fn announce(&self, name: &str, times: Times, who: Option<Vec<String>>) -> Result<(), String> {
        let all = self.inner().announces.clone();
        all.begin(self, name, times, who)
    }
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, a: &Object, heard: &Heard) -> Result<(), String> {
        let id = text(a, "id");
        if !is_identifier(id) {
            return Err("Parameter 'id' expects an identifier".into());
        }
        self.put(a, heard)
    }
    fn put(&self, a: &Object, heard: &Heard) -> Result<(), String> {
        let id = text(a, "id");
        let mut inner = self.inner();
        if inner.backs.iter().any(|b| b.id == id) {
            return Err(format!("Duplicate ID '{id}'"));
        }
        let mut back = Back { id: id.into(), kind: text(a, "type").into(), nets: Vec::new(), far: Vec::new(), hub: None, taken: false, down: None };
        if text(a, "type") == "hubport" {
            let hub = whole(a, "hubid").unwrap_or(0);
            let net = inner.hub(hub)?;
            if let Some(other) = a.get("netdev").and_then(Json::text) {
                let o = inner.backs.iter_mut().find(|b| b.id == other).ok_or_else(|| format!("netdev '{other}' not found"))?;
                if o.taken || o.far.len() != 1 {
                    return Err(format!("netdev '{other}' is already in use, or has several queues"));
                }
                // What it was in has nobody else.
                let far = o.far.remove(0).take_far().ok_or("it has no other end")?;
                o.far.push(net.add_far(far));
                (o.nets, o.taken) = (vec![net.clone()], true);
                back.taken = true;
            }
            (back.nets, back.hub) = (vec![net], Some(hub));
        } else {
            let (far, down) = open(a, heard)?;
            for f in far {
                let net = inner.net()?;
                back.far.push(net.add_far(f));
                back.nets.push(net);
            }
            back.down = down;
        }
        inner.backs.push(back);
        Ok(())
    }

    /// `info network`: each card with what it is joined to, the hubs, and what nobody has.
    pub fn info(&self) -> String {
        let inner = self.inner();
        let line = |b: &Back, n: usize, far: &Port| format!("{}: index={n},type={},{}\n", b.id, b.kind, far.info());
        let mut out = String::new();
        for c in &inner.cards {
            let b = inner.backs.iter().find(|b| c.of.as_deref() == Some(b.id.as_str()));
            for n in 0..c.ports.len() {
                out += &format!("{}: index={n},type=nic,{}\n", c.said.0, c.said.1);
                if let Some((b, far)) = b.and_then(|b| Some((b, b.far.get(n)?))) {
                    out += &format!(" \\ {}", line(b, n, far));
                }
            }
        }
        for (id, net) in &inner.hubs {
            out += &format!("hub {id}\n");
            for b in inner.backs.iter().filter(|b| b.nets.iter().any(|n| Arc::ptr_eq(n, net))) {
                b.far.iter().enumerate().for_each(|(n, far)| out += &format!(" \\ {}", line(b, n, far)));
            }
        }
        for b in inner.backs.iter().filter(|b| !b.taken) {
            b.far.iter().enumerate().for_each(|(n, far)| out += &line(b, n, far));
        }
        out
    }

    fn remove(&self, id: &str) -> Result<(), Fault> {
        let mut inner = self.inner();
        let Some(n) = inner.backs.iter().position(|b| b.id == id) else {
            return Err(Fault::new("DeviceNotFound", format!("Device '{id}' not found")));
        };
        let gone = inner.backs.remove(n);
        gone.far.iter().for_each(Port::remove);
        // Its card stays, without a cable.
        inner.cards.iter().filter(|c| c.of.as_deref() == Some(id)).flat_map(|c| &c.ports).for_each(|p| p.set_link(false));
        // Its script may take long, and nobody waits for it but whoever asked.
        drop(inner);
        drop(gone);
        Ok(())
    }

    /// Where the filters of one are.
    pub fn filtered(&self, id: &str) -> Result<Port, String> {
        let inner = self.inner();
        let b = inner.backs.iter().find(|b| b.id == id).ok_or("Parameter 'netdev' expects a network backend id")?;
        if b.hub.is_some() || b.nets.iter().any(|n| inner.hubs.iter().any(|h| Arc::ptr_eq(&h.1, n))) {
            return Err("a filter of a port of a hub is not there yet".into());
        }
        match &b.far[..] {
            [one] => Ok(one.clone()),
            _ => Err("multiqueue is not supported".into()),
        }
    }
    /// The number of a filter of `of`.
    pub fn filter(&self, name: &str, of: &str) -> Result<u64, String> {
        let inner = self.inner();
        let (_, its, n) = inner.filters.iter().find(|f| f.0 == name).ok_or_else(|| format!("filter '{name}' not found"))?;
        if its == of { Ok(*n) } else { Err(format!("filter '{name}' belongs to a different netdev")) }
    }
    pub fn add_filter(&self, name: &str, of: &str, n: u64) {
        self.inner().filters.push((name.into(), of.into(), n));
    }
    /// It has gone.
    pub fn remove_filter(&self, name: &str) {
        self.inner().filters.retain(|f| f.0 != name);
    }
    /// Those of one.
    fn filters_of(&self, id: &str) -> Vec<String> {
        self.inner().filters.iter().filter(|f| f.1 == id).map(|f| f.0.clone()).collect()
    }

    /// What a card is told of its outside before it is made: its address, if nobody gave it one, and how many queues there are.
    pub fn prepare(&self, kind: &Kind, of: Option<&str>, options: &mut Options) -> Result<(), String> {
        let mut inner = self.inner();
        if let Some(id) = of {
            let b = inner.backs.iter().find(|b| b.id == id).ok_or_else(|| format!("Property '{}.netdev' can't find value '{id}'", kind.name))?;
            if b.taken {
                return Err(format!("Property '{}.netdev' can't take value '{id}', it's in use", kind.name));
            }
            if b.nets.len() > 1 && has(kind.options, "queues") {
                options.0.push(("queues".into(), b.nets.len().to_string()));
            }
        }
        match options.text("mac") {
            // One that is wrong is refused by the card.
            Some(text) => inner.addresses.extend(address_of(text)),
            None => {
                let mut free = FIRST;
                while inner.addresses.contains(&free) {
                    free[5] = free[5].checked_add(1).ok_or("there are too many cards without an address of their own")?;
                }
                inner.addresses.push(free);
                options.0.push(("mac".into(), free.map(|b| format!("{b:02x}")).join(":")));
            }
        }
        Ok(())
    }
    /// For the thread that hears the guest of a card with one queue, so that it does all of the work of that card.
    pub fn ends(&self, slot: &Slot) -> Option<oxhive_engine_net::Ends> {
        let inner = self.inner();
        let card = inner.cards.iter().find(|c| c.name == slot.name())?;
        if let [port] = &card.ports[..] { port.lend_thread() } else { None }
    }
    /// The card is joined to its outside. One without any has a cable that goes nowhere.
    /// `model` and `mac` are only to be told; without `id` its name for people is made of the model.
    pub fn join(&self, name: &str, (id, model, mac): (Option<&str>, &str, &str), of: Option<&str>, machine: &Arc<Machine>, slot: &Arc<Slot>) -> Result<(), String> {
        let mut inner = self.inner();
        let nets = match of.and_then(|id| inner.backs.iter_mut().find(|b| b.id == id)) {
            Some(b) => {
                b.taken = true;
                b.nets.clone()
            }
            None => vec![inner.net()?],
        };
        let memory = Arc::new(Mutex::new(Memory::default()));
        // The machine may live longer than the card.
        let sees = Arc::downgrade(&memory);
        let told: Arc<OnceLock<Vec<Port>>> = Arc::default();
        let tells = Arc::downgrade(&told);
        machine.watch_open_memory(Arc::new(move |m| {
            if let Some(sees) = sees.upgrade() {
                *sees.lock().unwrap_or_else(PoisonError::into_inner) = m.clone();
            }
            if let Some(tells) = tells.upgrade() {
                tells.get().into_iter().flatten().for_each(Port::memory_changed);
            }
        }));
        let mut ports = Vec::new();
        machine.set_outside(slot, |back| {
            ports = nets.iter().map(|n| n.add_card(back.clone())).collect();
            if model.starts_with("virtio-net") {
                ports.iter().for_each(Port::take_short);
            }
            let _ = told.set(ports.clone());
            Box::new(Cable::new(ports.clone(), memory).in_bursts())
        });
        let line = slot.shape().lines_in.iter().find(|l| model.starts_with("virtio-net") && l.name == "device").map(|l| l.first);
        let card = (Arc::downgrade(machine), Arc::downgrade(slot), line);
        let what = format!("model={model},macaddr={mac}");
        // One that nobody has: some may have been taken out.
        let free = || (0..).map(|n| format!("{model}.{n}")).find(|name| inner.cards.iter().all(|c| c.said.0 != *name)).unwrap_or_default();
        let said = (id.map_or_else(free, String::from), what);
        inner.cards.push(Card { name: name.into(), of: of.map(String::from), nets, ports, _tells: told, said, own: address_of(mac).unwrap_or_default(), card });
        Ok(())
    }
    /// The card has gone, or could not be made: its outside is free for another one, and so is its address.
    pub fn leave(&self, name: &str, address: Option<&str>) {
        let mut inner = self.inner();
        if let Some(n) = address.and_then(address_of).and_then(|a| inner.addresses.iter().position(|o| *o == a)) {
            inner.addresses.swap_remove(n);
        }
        let Some(n) = inner.cards.iter().position(|c| c.name == name) else { return };
        let card = inner.cards.remove(n);
        card.ports.iter().for_each(Port::remove);
        // Another with the same name may be there since.
        let its = |b: &Back| b.nets.iter().zip(&card.nets).any(|(a, b)| Arc::ptr_eq(a, b));
        inner.backs.iter_mut().filter(|b| Some(&b.id) == card.of.as_ref() && its(b)).for_each(|b| b.taken = false);
    }

    /// The cable of a card, by its name or by that of its outside.
    fn set_link(&self, name: &str, up: bool) -> Result<(), Fault> {
        let inner = self.inner();
        let far = inner.backs.iter().filter(|b| b.id == name).flat_map(|b| &b.far);
        let cards = inner.cards.iter().filter(|c| c.name == name || c.of.as_deref() == Some(name)).flat_map(|c| &c.ports);
        let all: Vec<&Port> = far.chain(cards).collect();
        if all.is_empty() && !inner.backs.iter().any(|b| b.id == name) {
            return Err(Fault::new("DeviceNotFound", format!("Device '{name}' not found")));
        }
        all.iter().for_each(|p| p.set_link(up));
        Ok(())
    }

    /// While the machine does not run nothing is read nor given.
    pub fn go(&self, on: bool) {
        let mut inner = self.inner();
        inner.going = on;
        inner.all().for_each(|n| n.hold(!on));
    }
    /// Before the program ends: the scripts of the taps.
    pub fn close(&self) {
        let all = std::mem::take(&mut self.inner().backs);
        all.iter().flat_map(|b| &b.far).for_each(Port::remove);
    }
}

/// Those that are made here.
pub const KINDS: &[&str] = &["bridge", "dgram", "hubport", "socket", "stream", "tap"];

type Opened = (Vec<Box<dyn Far>>, Option<Down>);

/// The ends of one, and what is to be done when it is not used any more.
fn open(a: &Object, heard: &Heard) -> Result<Opened, String> {
    let one = |far: Box<dyn Far>| Ok((vec![far], None));
    match text(a, "type") {
        "tap" => tap(a),
        "bridge" => one(Box::new(helped(a)?)),
        "socket" => one(socket(a)?),
        "stream" => one(stream(a, heard)?),
        "dgram" => one(dgram(a)?),
        other => Err(format!("a net of type '{other}' is not there yet")),
    }
}

fn io(what: impl std::fmt::Display) -> impl FnOnce(std::io::Error) -> String {
    move |e| format!("{what}: {}", plain(&e))
}

fn helped(a: &Object) -> Result<Tap, String> {
    let of = |key, others| a.get(key).and_then(Json::text).unwrap_or(others);
    let (helper, bridge) = (of("helper", HELPER), of("br", BRIDGE));
    let fd = script::help(helper, bridge)?;
    let said = if text(a, "type") == "bridge" { format!("helper={helper},br={bridge}") } else { format!("helper={helper}") };
    Ok(Tap::given(fd).map_err(io("the tap of the helper"))?.says(said))
}

fn tap(a: &Object) -> Result<Opened, String> {
    let has = |key: &str| a.get(key).is_some();
    if yes(a, "vhost") == Some(true) || (yes(a, "vhostforce") == Some(true) && yes(a, "vhost").is_none()) || ["vhostfd", "vhostfds", "poll-us"].iter().any(|k| has(k)) {
        return Err("vhost is not there yet".into());
    }
    let without = |keys: &[&str], with: &str| match keys.iter().any(|k| has(k)) {
        true => Err(format!("{} are invalid with {with}=", keys.iter().map(|k| format!("{k}=")).collect::<Vec<_>>().join(", "))),
        false => Ok(()),
    };
    let mut down = None;
    let one = |fd: &str| Tap::given(given(fd)?).map_err(|e| format!("{}: Can't use file descriptor {fd}: {}", text(a, "id"), plain(&e)));
    let all = if has("fd") {
        without(&["ifname", "script", "downscript", "vnet_hdr", "helper", "queues", "fds"], "fd")?;
        vec![one(text(a, "fd"))?]
    } else if has("fds") {
        without(&["ifname", "script", "downscript", "vnet_hdr", "helper", "queues"], "fds")?;
        text(a, "fds").split(':').take(MOST_QUEUES).map(one).collect::<Result<_, _>>()?
    } else if has("helper") {
        without(&["ifname", "script", "downscript", "vnet_hdr", "queues"], "helper")?;
        vec![helped(a)?]
    } else {
        let queues = whole::<usize>(a, "queues").unwrap_or(1);
        if queues == 0 || queues > MOST_QUEUES {
            return Err(format!("Parameter 'queues' expects a number from 1 to {MOST_QUEUES}"));
        }
        let mut name = text(a, "ifname").to_string();
        let mut all = Vec::new();
        for n in 0..queues {
            let (tap, its) = Tap::open(&name, queues > 1, yes(a, "vnet_hdr")).map_err(|e| plain(&e))?;
            name = its;
            if n == 0 {
                let script = |key, others| Some(a.get(key).and_then(Json::text).unwrap_or(others)).filter(|s| !matches!(*s, "" | "no"));
                if let Some(up) = script("script", UP) {
                    script::run(up, &name)?;
                }
                down = script("downscript", DOWN).map(|s| Down { script: s.into(), tap: name.clone() });
            }
            let of = |key, usual| a.get(key).and_then(Json::text).unwrap_or(usual).to_string();
            all.push(tap.says(format!("ifname={name},script={},downscript={}", of("script", UP), of("downscript", DOWN))));
        }
        all
    };
    // 0 is without a limit.
    if let Some(n) = whole::<u64>(a, "sndbuf").filter(|n| *n != 0) {
        let n = i32::try_from(n).unwrap_or(i32::MAX);
        all.iter().try_for_each(|t| t.set_buffer(n)).map_err(io("TUNSETSNDBUF ioctl failed"))?;
    }
    Ok((all.into_iter().map(|t| Box::new(t) as Box<dyn Far>).collect(), down))
}

/// `HOST:PORT`, only of IPv4 as in the original.
fn place(text: &str) -> Result<SocketAddr, String> {
    let (host, port) = text.rsplit_once(':').ok_or_else(|| format!("host address '{text}' doesn't contain ':' separating host from port"))?;
    addresses(host, port, Some(false), true)?.first().copied().ok_or_else(|| format!("{text}: there is no such place"))
}
fn four(a: SocketAddr) -> Result<std::net::SocketAddrV4, String> {
    if let SocketAddr::V4(a) = a { Ok(a) } else { Err(format!("{a} is not of IPv4")) }
}

fn socket(a: &Object) -> Result<Box<dyn Far>, String> {
    let of = |key: &str| a.get(key).and_then(Json::text);
    let ways: Vec<(&str, &str)> = ["fd", "listen", "connect", "mcast", "udp"].into_iter().filter_map(|k| Some((k, of(k)?))).collect();
    let [(way, to)] = ways[..] else {
        return Err("exactly one of listen=, connect=, mcast= or udp= is required".into());
    };
    let here = of("localaddr");
    if here.is_some() && !matches!(way, "mcast" | "udp") {
        return Err("localaddr= is only valid with mcast= or udp=".into());
    }
    let bad = || io(format!("{way}={to}"));
    Ok(match way {
        "fd" => {
            let fd = given(to)?;
            match socket_type(&fd) {
                Ok(SocketType::DGRAM) => Box::new(Dgram::given(fd).map_err(bad())?.old()),
                Ok(SocketType::STREAM) => Box::new(Stream::given(fd).map_err(bad())?.keeps()),
                _ => return Err(format!("fd={to}: it is not a socket of packets nor of a connection")),
            }
        }
        "listen" => Box::new(Stream::listen(Address::Inet(place(to)?)).map_err(bad())?.keeps()),
        "connect" => Box::new(Stream::connect(Address::Inet(place(to)?), None).map_err(bad())?.keeps()),
        "mcast" => {
            let by = here.map(|h| h.parse::<Ipv4Addr>().map_err(|_| format!("localaddr={h}: it is not an address of IPv4"))).transpose()?;
            Box::new(Dgram::group(four(place(to)?)?, by).map_err(|e| plain(&e))?.old())
        }
        _ => {
            let here = here.ok_or("localaddr= is mandatory with udp=")?;
            Box::new(Dgram::between(&Address::Inet(place(here)?), &Address::Inet(place(to)?)).map_err(bad())?.old())
        }
    })
}

/// Where a socket is, as QMP says it: each of the places that it may be.
enum Place {
    At(Vec<Address>),
    Given(String),
}
fn address(a: &Object, server: bool) -> Result<Place, String> {
    match text(a, "type") {
        "inet" => {
            let only = match (yes(a, "ipv4"), yes(a, "ipv6")) {
                (Some(true), None | Some(false)) | (None, Some(false)) => Some(false),
                (None | Some(false), Some(true)) | (Some(false), None) => Some(true),
                (Some(false), Some(false)) => return Err("Cannot disable IPv4 and IPv6 at same time".into()),
                _ => None,
            };
            let port = text(a, "port");
            let first: u16 = port.parse().map_err(|_| format!("Parameter 'port' expects a number: '{port}'"))?;
            let last = whole::<u16>(a, "to").filter(|_| server).unwrap_or(first);
            let mut all = Vec::new();
            for port in first..=last {
                all.extend(addresses(text(a, "host"), &port.to_string(), only, server)?.into_iter().map(Address::Inet));
            }
            Ok(Place::At(all))
        }
        "unix" if yes(a, "abstract") == Some(true) => Ok(Place::At(vec![Address::Abstract { name: text(a, "path").into(), tight: yes(a, "tight") != Some(false) }])),
        "unix" => Ok(Place::At(vec![Address::Unix(text(a, "path").into())])),
        "fd" => Ok(Place::Given(text(a, "str").into())),
        other => Err(format!("a socket of type '{other}' is not there yet")),
    }
}
/// The first one with which it goes well.
fn first<T>(all: Vec<Address>, call: impl Fn(Address) -> std::io::Result<T>) -> Result<T, String> {
    let mut bad = "there is no such place".to_string();
    for a in all {
        let said = a.to_string();
        match call(a) {
            Ok(it) => return Ok(it),
            Err(e) => bad = format!("{said}: {}", plain(&e)),
        }
    }
    Err(bad)
}
fn within<'a>(a: &'a Object, key: &str) -> Option<&'a Object> {
    a.get(key).and_then(Json::object)
}

fn stream(a: &Object, heard: &Heard) -> Result<Box<dyn Far>, String> {
    let server = yes(a, "server") == Some(true);
    let again = match (whole::<u64>(a, "reconnect"), whole::<u64>(a, "reconnect-ms")) {
        (Some(_), Some(_)) => return Err("'reconnect' and 'reconnect-ms' are mutually exclusive".into()),
        (None, None) => None,
        _ if server => return Err("'reconnect' and 'reconnect-ms' options are incompatible with socket in server mode".into()),
        (s, ms) => s.map(Duration::from_secs).or(ms.map(Duration::from_millis)).filter(|d| !d.is_zero()),
    };
    let to = address(within(a, "addr").ok_or("Parameter 'addr' is missing")?, server)?;
    let far = match to {
        Place::Given(_) if server => return Err("a socket that is given and waits for somebody is not there yet".into()),
        Place::Given(fd) => Stream::given(given(&fd)?).map_err(io(format!("fd={fd}")))?,
        Place::At(all) if server => first(all, Stream::listen)?,
        Place::At(all) => first(all, |a| Stream::connect(a, again))?,
    };
    let (heard, id) = (heard.clone(), text(a, "id").to_string());
    Ok(Box::new(far.told(Arc::new(move |who| heard.say(What::Net(id.clone(), who.cloned()))))))
}

fn dgram(a: &Object) -> Result<Box<dyn Far>, String> {
    let (here, there) = (within(a, "local"), within(a, "remote"));
    let kind = |o: &Object| text(o, "type").to_string();
    let there_is = there.map(|t| address(t, false)).transpose()?;
    if let Some(Place::At(all)) = &there_is
        && let Some(Address::Inet(SocketAddr::V4(group))) = all.first()
        && group.ip().is_multicast()
    {
        let by = match here.map(|h| address(h, true)).transpose()? {
            None => None,
            Some(Place::Given(_)) => return Err("a socket that is given is not for a group".into()),
            Some(Place::At(h)) => match h.first() {
                Some(Address::Inet(SocketAddr::V4(h))) => Some(*h.ip()),
                _ => return Err("'local' has to be of IPv4 for a group".into()),
            },
        };
        return Ok(Box::new(Dgram::group(*group, by).map_err(|e| plain(&e))?));
    }
    let here = here.ok_or("dgram requires local= parameter")?;
    match (address(here, true)?, there_is) {
        (Place::Given(_), Some(_)) => Err("don't set remote with local.fd".into()),
        (Place::Given(fd), None) => Ok(Box::new(Dgram::given(given(&fd)?).map_err(io(format!("fd={fd}")))?)),
        (_, None) => Err("type=inet or type=unix requires remote parameter".into()),
        (Place::At(h), Some(Place::At(t))) if there.map(kind) == Some(kind(here)) => {
            let to = t.first().ok_or("there is no such place")?;
            Ok(Box::new(first(h, |h| Dgram::between(&h, to))?))
        }
        _ => Err("remote and local types must be the same".into()),
    }
}

/// The event of somebody that came or went away.
pub fn told(e: &Engine, id: &str, who: Option<&Address>) {
    let id = ("netdev-id", Json::from(id));
    match who {
        None => e.events.tell("NETDEV_STREAM_DISCONNECTED", Some(object([id]))),
        Some(a) => {
            let addr = match a {
                Address::Unix(p) => object([("path", p.display().to_string().as_str().into()), ("type", "unix".into())]),
                Address::Abstract { name, tight } => object([("path", name.as_str().into()), ("tight", (*tight).into()), ("abstract", true.into()), ("type", "unix".into())]),
                Address::Inet(a) => object([
                    ("ipv4", a.is_ipv4().into()),
                    ("ipv6", a.is_ipv6().into()),
                    ("host", a.ip().to_string().as_str().into()),
                    ("port", a.port().to_string().as_str().into()),
                    ("type", "inet".into()),
                ]),
            };
            e.events.tell("NETDEV_STREAM_CONNECTED", Some(object([id, ("addr", addr)])));
        }
    }
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::NETDEV_ADD, |e, a| {
        e.nets.add(a, e.heard())?;
        Ok(nothing())
    }),
    Order::new(orders::NETDEV_DEL, |e, a| {
        let id = text(a, "id");
        // Its filters go with it.
        for name in e.nets.filters_of(id) {
            things::remove(e, &name)?;
        }
        e.nets.remove(id).map(|()| nothing())
    }),
    Order::new(orders::ANNOUNCE_SELF, |e, a| {
        let number = |key: &str| whole::<i64>(a, key).unwrap_or(0).max(0) as u64;
        let ms = |key: &str| Duration::from_millis(number(key));
        let times = Times { initial: ms("initial"), step: ms("step"), max: ms("max"), rounds: number("rounds") };
        let who = match a.get("interfaces") {
            Some(Json::List(all)) => Some(all.iter().filter_map(Json::text).map(String::from).collect()),
            _ => None,
        };
        e.nets.announce(text(a, "id"), times, who)?;
        Ok(nothing())
    }),
    Order::new(orders::SET_LINK, |e, a| e.nets.set_link(text(a, "name"), yes(a, "up") == Some(true)).map(|()| nothing())),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn with(nets: &Nets, heard: &Heard, text: &str) -> Result<(), String> {
        read(text).and_then(|a| nets.add(&a, heard))
    }

    #[test]
    fn how_each_one_is() {
        let (nets, heard) = (Nets::default(), Heard::new(channel().0));
        let name = format!("oxhive-info-{}", std::process::id());
        with(&nets, &heard, &format!("stream,id=a,server=on,addr.type=unix,addr.path={name},addr.abstract=on")).unwrap();
        assert_eq!(nets.info(), "a: index=0,type=stream,listening\n");
        with(&nets, &heard, &format!("stream,id=b,server=off,addr.type=unix,addr.path={name},addr.abstract=on")).unwrap();
        let both = format!("a: index=0,type=stream,unix:{name}\nb: index=0,type=stream,unix:{name}\n");
        let begun = std::time::Instant::now();
        while nets.info() != both {
            assert!(begun.elapsed() < Duration::from_secs(20), "{}", nets.info());
            std::thread::sleep(Duration::from_millis(1));
        }
        nets.remove("a").unwrap();
        nets.remove("b").unwrap();
        with(&nets, &heard, "socket,id=c,mcast=230.0.0.1:1234").unwrap();
        with(&nets, &heard, "dgram,id=d,remote.type=inet,remote.host=230.0.0.1,remote.port=1234").unwrap();
        assert_eq!(nets.info(), "c: index=0,type=socket,socket: mcast=230.0.0.1:1234\nd: index=0,type=dgram,mcast=230.0.0.1:1234\n");
    }

    #[test]
    fn it_says_where_it_is_until_it_is_told_not_to() {
        let (nets, heard) = (Nets::default(), Heard::new(channel().0));
        with(&nets, &heard, "hubport,id=a,hubid=0").unwrap();
        let (ours, theirs) = std::os::unix::net::UnixDatagram::pair().unwrap();
        theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let net = nets.inner().hub(0).unwrap();
        net.add_far(Box::new(Dgram::given(ours.into()).unwrap()));
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
        let kind = oxhive_engine_cards::KINDS.iter().find(|k| k.name == "e1000").unwrap();
        let card = machine.add("c", kind.make(&Options(vec![])).unwrap()).unwrap();
        nets.join("c", (Some("c"), "e1000", "52:54:00:12:34:56"), Some("a"), &machine, &card).unwrap();
        let ms = Duration::from_millis;
        let times = Times { initial: ms(5), step: ms(1), max: ms(10), rounds: 1 << 40 };
        nets.announce("bob", times, None).unwrap();
        let mut got = [0; 100];
        for _ in 0..5 {
            assert_eq!(theirs.recv(&mut got).unwrap(), 60);
            assert_eq!(got[..60], whereabouts([0x52, 0x54, 0, 0x12, 0x34, 0x56]));
        }
        let count = || nets.inner().announces.clone().count();
        // Another one with its name, for a card that there is not; and then none.
        nets.announce("bob", times, Some(vec!["other".into()])).unwrap();
        assert_eq!(count(), 1);
        nets.announce("bob", Times { rounds: 0, ..times }, None).unwrap();
        assert_eq!(count(), 0);
        theirs.set_read_timeout(Some(ms(300))).unwrap();
        while theirs.recv(&mut got).is_ok() {}
        // One that ends by itself says it as many times as it has to.
        nets.announce("", Times { rounds: 3, ..times }, Some(vec!["c".into()])).unwrap();
        assert_eq!((0..5).filter(|_| theirs.recv(&mut got).is_ok()).count(), 3);
        assert_eq!(count(), 0);
    }

    #[test]
    fn a_card_and_its_outside_in_one() {
        let (nets, heard) = (Nets::default(), Heard::new(channel().0));
        let of = |text: &str, n| Nic::read(text, n).and_then(|n| n.open(&nets, &heard, "e1000"));
        let v = of("hubport,hubid=0,model=virtio,mac=52:54:00:12:34:60", 7).unwrap();
        assert_eq!(["driver", "netdev", "mac"].map(|k| v.get(k)), [Some("virtio-net-pci"), Some("#net007"), Some("52:54:00:12:34:60")]);
        let v = of("hubport,id=x,hubid=0", 8).unwrap();
        assert_eq!(["driver", "netdev", "mac"].map(|k| v.get(k)), [Some("e1000"), Some("x"), None]);
        assert_eq!(of("", 9).err().unwrap(), "a net of type 'user' is not there yet");
        assert_eq!(of("hubport,id=#x,hubid=0", 10).err().unwrap(), "Parameter 'id' expects an identifier");
    }

    #[test]
    fn what_is_wrong_in_a_net_is_said() {
        let (nets, heard) = (Nets::default(), Heard::new(channel().0));
        for (text, wanted) in [
            ("tap", "Parameter 'id' is missing"),
            ("x,id=a", "Parameter 'type' does not accept value 'x'"),
            ("user,id=a", "a net of type 'user' is not there yet"),
            ("tap,id=a,vhost=on", "vhost is not there yet"),
            ("tap,id=a,fd=9,script=x", "ifname=, script=, downscript=, vnet_hdr=, helper=, queues=, fds= are invalid with fd="),
            ("tap,id=a,queues=0", "Parameter 'queues' expects a number from 1 to 1024"),
            ("tap,id=a,helper=/bin/false", "bridge helper failed"),
            ("socket,id=a", "exactly one of listen=, connect=, mcast= or udp= is required"),
            ("socket,id=a,listen=:0,connect=:1", "exactly one of"),
            ("socket,id=a,listen=:0,localaddr=x", "localaddr= is only valid with mcast= or udp="),
            ("socket,id=a,udp=127.0.0.1:9", "localaddr= is mandatory with udp="),
            ("socket,id=a,mcast=1.2.3.4:9", "specified mcastaddr 1.2.3.4 (0x01020304) does not contain a multicast address"),
            ("socket,id=a,connect=x", "host address 'x' doesn't contain ':' separating host from port"),
            ("stream,id=a", "Parameter 'addr' is missing"),
            ("stream,id=a,server=on,reconnect-ms=1,addr.type=unix,addr.path=/x", "incompatible with socket in server mode"),
            ("dgram,id=a", "dgram requires local= parameter"),
            ("dgram,id=a,local.type=unix,local.path=/x", "type=inet or type=unix requires remote parameter"),
            ("dgram,id=a,local.type=unix,local.path=/x,remote.type=inet,remote.host=127.0.0.1,remote.port=9", "remote and local types must be the same"),
            ("hubport,id=a,hubid=0,netdev=b", "netdev 'b' not found"),
        ] {
            let said = with(&nets, &heard, text).unwrap_err();
            assert!(said.contains(wanted), "{text}: {said}");
        }
        assert_eq!(with(&nets, &heard, "socket,id=a,listen=127.0.0.1:0"), Ok(()));
        assert_eq!(with(&nets, &heard, "socket,id=a,listen=127.0.0.1:0"), Err("Duplicate ID 'a'".into()));
        assert_eq!(with(&nets, &heard, "hubport,id=b,hubid=3,netdev=a"), Ok(()));
        assert!(with(&nets, &heard, "hubport,id=c,hubid=3,netdev=a").is_err());
        assert_eq!(nets.set_link("x", true).map_err(|f| f.text), Err("Device 'x' not found".into()));
        assert!(nets.set_link("a", false).is_ok() && nets.remove("a").is_ok() && nets.remove("a").is_err());
    }

    #[test]
    fn cards_have_addresses_of_their_own() {
        let (nets, heard) = (Nets::default(), Heard::new(channel().0));
        with(&nets, &heard, "socket,id=a,listen=127.0.0.1:0").unwrap();
        let kind = oxhive_engine_cards::KINDS.iter().find(|k| k.name == "e1000").unwrap();
        let address = |given: &[(&str, &str)], of| {
            let mut o = Options(given.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
            nets.prepare(kind, of, &mut o).map(|()| o.text("mac").unwrap_or_default().to_string())
        };
        assert_eq!(address(&[("mac", "52:54:00:12:34:57")], None), Ok("52:54:00:12:34:57".into()));
        assert_eq!(address(&[], Some("a")), Ok("52:54:00:12:34:56".into()));
        assert_eq!(address(&[], None), Ok("52:54:00:12:34:58".into()));
        assert_eq!(address(&[], Some("b")), Err("Property 'e1000.netdev' can't find value 'b'".into()));
    }
}
