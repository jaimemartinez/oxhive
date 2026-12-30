// Spec: docs/engine-specs/qmp.md
// From: monitor/qmp.c
// From: monitor/qmp-cmds-control.c
// From: monitor/monitor.c
//
// Copyright (c) 2003-2004 Fabrice Bellard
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
//! QMP: the channel by which programs give orders to a machine, and what is looked at before an order is carried out.
//!
//! An order is one line in a table ([`Order`]): its arguments, what it gives, and the function that does it. The checks and `query-qmp-schema` come out of the same line, so what the program says of itself
//! is what it does.
use crate::json::{Json, Reader};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Instant, SystemTime};

/// What an argument or an answer is.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Text,
    Yes,
    /// Of 64 bits with a sign.
    Int,
    /// A whole number with fewer bits, or without a sign: its name, the least and the most.
    Short(&'static str, i64, i64),
    /// Of 64 bits without a sign, also for a size.
    Size,
    Number,
    Null,
    Any,
    /// One of these words.
    Word(&'static [&'static str]),
    List(&'static Kind),
    Object(&'static [Member]),
    /// Only of what [`by`] gives: more members, others for each word that another member has.
    Cases(&'static str, &'static [Case]),
}

/// A word, and the members that there are with it.
pub type Case = (&'static str, &'static [Member]);

impl Kind {
    pub const NOTHING: Kind = Kind::Object(&[]);
    pub const U8: Kind = Kind::Short("uint8_t", 0, u8::MAX as i64);
    pub const U16: Kind = Kind::Short("uint16_t", 0, u16::MAX as i64);
    pub const U32: Kind = Kind::Short("uint32_t", 0, u32::MAX as i64);
}

#[derive(Clone, Copy, Debug)]
pub struct Member {
    pub name: &'static str,
    pub kind: Kind,
    pub optional: bool,
}

/// One that has to be there.
pub const fn must(name: &'static str, kind: Kind) -> Member {
    Member { name, kind, optional: false }
}
pub const fn may(name: &'static str, kind: Kind) -> Member {
    Member { name, kind, optional: true }
}

/// Among the members of an object, those that depend on which word `tag` has, that is one of the others. A word without a case has no more members.
pub const fn by(tag: &'static str, cases: &'static [Case]) -> Member {
    Member { name: "", kind: Kind::Cases(tag, cases), optional: true }
}

/// All that an object with these values has, with those of its case.
pub(crate) fn having(members: &'static [Member], value: &Json) -> Vec<&'static Member> {
    let mut out = Vec::new();
    for m in members {
        match m.kind {
            Kind::Cases(tag, cases) => {
                let word = value.get(tag).and_then(Json::text);
                if let Some((_, more)) = cases.iter().find(|(w, _)| Some(*w) == word) {
                    out.extend(having(more, value));
                }
            }
            _ => out.push(m),
        }
    }
    out
}

/// Why an order was not carried out.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub class: &'static str,
    pub text: String,
}

impl Fault {
    pub fn new(class: &'static str, text: impl Into<String>) -> Fault {
        Fault { class, text: text.into() }
    }
    fn json(self) -> Json {
        Json::object([("class", self.class.into()), ("desc", self.text.into())])
    }
}
impl From<String> for Fault {
    fn from(text: String) -> Fault {
        Fault::new("GenericError", text)
    }
}
impl From<&str> for Fault {
    fn from(text: &str) -> Fault {
        text.to_string().into()
    }
}

pub struct Order<E: 'static> {
    pub name: &'static str,
    pub takes: &'static [Member],
    pub gives: Kind,
    /// It may be given with `exec-oob`: then it does not wait for those before it, and nothing in it may wait.
    pub at_once: bool,
    /// It may be given before the machine is made.
    pub early: bool,
    /// Its arguments have been looked at.
    pub run: fn(&E, &Json) -> Result<Json, Fault>,
}

impl<E> Order<E> {
    pub const fn new(name: &'static str, takes: &'static [Member], gives: Kind, run: fn(&E, &Json) -> Result<Json, Fault>) -> Self {
        Order { name, takes, gives, at_once: false, early: false, run }
    }
    pub const fn early(mut self) -> Self {
        self.early = true;
        self
    }
    pub const fn at_once(mut self) -> Self {
        self.at_once = true;
        self
    }
}

/// An event, for the schema.
pub struct Event {
    pub name: &'static str,
    pub has: &'static [Member],
}

/// What gives the orders their meaning.
pub trait Engine: Send + Sync + Sized + 'static {
    /// In as many tables as there are who write them.
    fn orders(&self) -> &'static [&'static [Order<Self>]];
    fn events(&self) -> &'static [Event];
    fn is_made(&self) -> bool;
    /// The version, as `query-version` gives it.
    fn version(&self) -> Json;
    /// After each answer has been sent: the one that ends the program ends it here.
    fn answered(&self) {}
}

const AGREE: &str = "qmp_capabilities";
/// How many orders wait their turn in one channel.
const WAITING: usize = 8;

/// One program that gives orders.
pub struct Channel {
    pretty: bool,
    out: Mutex<Out>,
    /// It may give orders out of their turn.
    out_of_turn: AtomicBool,
}

struct Out {
    to: Box<dyn Write + Send>,
    agreed: bool,
    /// It does not take what it is sent.
    broken: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Channel {
    fn send(&self, out: &mut Out, what: &Json) {
        let mut line = what.write(self.pretty);
        line.push_str("\r\n");
        if !out.broken && out.to.write_all(line.as_bytes()).and_then(|()| out.to.flush()).is_err() {
            out.broken = true;
        }
    }

    /// Serves whoever is at the other end until it closes.
    pub fn serve<E: Engine>(engine: &E, events: &Events, from: impl Read + Send, to: impl Write + Send + 'static, pretty: bool) -> io::Result<()> {
        let me = Arc::new(Channel { pretty, out: Mutex::new(Out { to: Box::new(to), agreed: false, broken: false }), out_of_turn: AtomicBool::new(false) });
        lock(&events.0).channels.push(Arc::downgrade(&me));
        let hello = Json::object([("QMP", Json::object([("version", engine.version()), ("capabilities", Json::List(vec!["oob".into()]))]))]);
        me.send(&mut lock(&me.out), &hello);
        std::thread::scope(|s| {
            let (turn, next) = sync_channel::<Result<Json, String>>(WAITING);
            let worker = &me;
            s.spawn(move || {
                for order in next {
                    worker.carry_out(engine, order);
                }
            });
            let mut reader = Reader::new();
            let mut from = from;
            let mut bytes = vec![0; 1 << 16];
            loop {
                let n = match from.read(&mut bytes) {
                    Ok(0) => return Ok(()),
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                reader.feed(&bytes[..n], &mut |found| {
                    let now = me.out_of_turn.load(Ordering::Acquire) && found.as_ref().is_ok_and(|o| o.get("exec-oob").is_some() && o.get("execute").is_none());
                    if now {
                        me.carry_out(engine, found);
                    } else {
                        // It waits here when there are too many, and so does whoever sends them.
                        let _ = turn.send(found);
                    }
                });
            }
        })
    }

    fn carry_out<E: Engine>(&self, engine: &E, order: Result<Json, String>) {
        let mut answer = Vec::new();
        let result = match &order {
            Ok(o) => self.dispatch(engine, o),
            Err(text) => Err(text.clone().into()),
        };
        answer.push(match result {
            Ok(v) => ("return".to_string(), v),
            Err(f) => ("error".to_string(), f.json()),
        });
        if let Some(id) = order.as_ref().ok().and_then(|o| o.get("id")) {
            answer.push(("id".into(), id.clone()));
        }
        let agrees = order.as_ref().is_ok_and(|o| o.get("execute").and_then(Json::text) == Some(AGREE)) && answer[0].0 == "return";
        {
            let mut out = lock(&self.out);
            self.send(&mut out, &Json::Object(answer));
            // No event goes before this answer.
            out.agreed |= agrees;
        }
        engine.answered();
    }

    fn dispatch<E: Engine>(&self, engine: &E, order: &Json) -> Result<Json, Fault> {
        let Json::Object(members) = order else { return Err("QMP input must be a JSON object".into()) };
        let oob = self.out_of_turn.load(Ordering::Acquire);
        let mut name: Option<(&str, &str)> = None;
        let mut arguments = &Json::Object(Vec::new());
        for (member, value) in members {
            match member.as_str() {
                "execute" | "exec-oob" if member == "execute" || oob => {
                    let Some(text) = value.text() else { return Err(format!("QMP input member '{member}' must be a string").into()) };
                    if let Some((other, _)) = name {
                        return Err(format!("QMP input member '{member}' clashes with '{other}'").into());
                    }
                    name = Some((member, text));
                }
                "arguments" => match value {
                    Json::Object(_) => arguments = value,
                    _ => return Err("QMP input member 'arguments' must be an object".into()),
                },
                "id" => {}
                _ => return Err(format!("QMP input member '{member}' is unexpected").into()),
            }
        }
        let Some((how, name)) = name else { return Err("QMP input lacks member 'execute'".into()) };
        let agreed = lock(&self.out).agreed;
        let unknown = |text: String| Err(Fault::new("CommandNotFound", text));
        if name == AGREE {
            if agreed {
                return unknown("Capabilities negotiation is already complete, command ignored".into());
            }
            check(TAKES_AGREE, arguments, "")?;
            // There is only that one.
            let wants = matches!(arguments.get("enable"), Some(Json::List(l)) if !l.is_empty());
            self.out_of_turn.store(wants, Ordering::Release);
            return Ok(Json::Object(Vec::new()));
        }
        if !agreed {
            return unknown(format!("Expecting capabilities negotiation with '{AGREE}'"));
        }
        // These speak of the table itself.
        let own = matches!(name, "query-commands" | "query-qmp-schema");
        let found = engine.orders().iter().copied().flatten().find(|o| o.name == name);
        if found.is_none() && !own {
            return unknown(format!("The command {name} has not been found"));
        }
        if how == "exec-oob" && !found.is_some_and(|o| o.at_once) {
            return Err(format!("The command {name} does not support OOB").into());
        }
        if !engine.is_made() && found.is_some_and(|o| !o.early) {
            return Err(format!("The command '{name}' is permitted only after machine initialization has completed").into());
        }
        check(found.map_or(&[][..], |o| o.takes), arguments, "")?;
        match found {
            Some(o) => (o.run)(engine, arguments),
            None if name == "query-commands" => {
                let own = ["query-commands", "query-qmp-schema", AGREE].into_iter();
                Ok(Json::List(engine.orders().iter().copied().flatten().map(|o| o.name).chain(own).map(|n| Json::object([("name", n.into())])).collect()))
            }
            None => Ok(schema(engine)),
        }
    }
}

const TAKES_AGREE: &[Member] = &[may("enable", Kind::List(&Kind::Word(&["oob"])))];
const NAMED: Kind = Kind::Object(&[must("name", Kind::Text)]);

/// Whether an object is as it should be. `at` is the way to it, with a point at its end if it is not empty.
pub fn check(members: &'static [Member], value: &Json, at: &str) -> Result<(), Fault> {
    let Json::Object(given) = value else { return Ok(()) };
    let members = having(members, value);
    for m in &members {
        match value.get(m.name) {
            Some(v) => check_one(&m.kind, v, &format!("{at}{}", m.name), m.name)?,
            None if m.optional => {}
            None => return Err(format!("Parameter '{at}{}' is missing", m.name).into()),
        }
    }
    match given.iter().find(|(n, _)| !members.iter().any(|m| m.name == n)) {
        Some((n, _)) => Err(format!("Parameter '{at}{n}' is unexpected").into()),
        None => Ok(()),
    }
}

fn check_one(kind: &Kind, value: &Json, at: &str, name: &str) -> Result<(), Fault> {
    let other = |wanted: &str| Err(format!("Invalid parameter type for '{at}', expected: {wanted}").into());
    match (kind, value) {
        (Kind::Any | Kind::Cases(..), _) | (Kind::Text, Json::Text(_)) | (Kind::Yes, Json::Bool(_)) | (Kind::Int, Json::Int(_)) | (Kind::Null, Json::Null) => Ok(()),
        (Kind::Size, Json::Int(_) | Json::Big(_)) | (Kind::Number, Json::Int(_) | Json::Big(_) | Json::Real(_)) => Ok(()),
        (Kind::Short(_, least, most), Json::Int(n)) if (least..=most).contains(&n) => Ok(()),
        (Kind::Short(kind, ..), Json::Int(_)) => Err(format!("Parameter '{name}' expects {kind}").into()),
        (Kind::Word(words), Json::Text(t)) if words.contains(&t.as_str()) => Ok(()),
        (Kind::Word(_), Json::Text(t)) => Err(format!("Parameter '{name}' does not accept value '{t}'").into()),
        (Kind::List(of), Json::List(l)) => l.iter().enumerate().try_for_each(|(n, v)| check_one(of, v, &format!("{at}[{n}]"), name)),
        (Kind::Object(members), Json::Object(_)) => check(*members, value, &format!("{at}.")),
        (Kind::Size, _) => Err(format!("Parameter '{at}' expects uint64").into()),
        (Kind::Text | Kind::Word(_), _) => other("string"),
        (Kind::Yes, _) => other("boolean"),
        (Kind::Int | Kind::Short(..), _) => other("integer"),
        (Kind::Number, _) => other("number"),
        (Kind::Null, _) => other("null"),
        (Kind::List(_), _) => other("array"),
        (Kind::Object(_), _) => other("object"),
    }
}

/// The answer to `query-qmp-schema`: every order and event, and the types that they use. The same shape is the same type.
struct Schema {
    list: Vec<Json>,
    names: HashMap<String, String>,
}

impl Schema {
    fn builtin(&mut self, name: &str, json: &str) -> String {
        if self.names.insert(name.into(), name.into()).is_none() {
            self.list.push(Json::object([("name", name.into()), ("meta-type", "builtin".into()), ("json-type", json.into())]));
        }
        name.into()
    }
    fn kind(&mut self, kind: &Kind) -> String {
        let (key, name, rest): (String, Option<String>, Vec<(&str, Json)>) = match kind {
            Kind::Text => return self.builtin("str", "string"),
            Kind::Yes => return self.builtin("bool", "boolean"),
            Kind::Int | Kind::Short(..) | Kind::Size => return self.builtin("int", "int"),
            Kind::Number => return self.builtin("number", "number"),
            Kind::Null => return self.builtin("null", "null"),
            Kind::Any => return self.builtin("any", "value"),
            Kind::Word(words) => {
                let members = words.iter().map(|w| Json::object([("name", (*w).into())])).collect();
                let values = words.iter().map(|w| (*w).into()).collect();
                (format!("{words:?}"), None, vec![("meta-type", "enum".into()), ("members", Json::List(members)), ("values", Json::List(values))])
            }
            Kind::List(of) => {
                let of = self.kind(of);
                (format!("[{of}]"), Some(format!("[{of}]")), vec![("meta-type", "array".into()), ("element-type", of.into())])
            }
            Kind::Object(members) => {
                let mut key = "{".to_string();
                let mut rest = vec![("meta-type", "object".into())];
                let mut cases = members.iter().filter_map(|m| if let Kind::Cases(tag, cases) = m.kind { Some((tag, cases)) } else { None });
                if let Some((tag, cases)) = cases.next() {
                    let words: Vec<&str> = match members.iter().find(|m| m.name == tag).map(|m| m.kind) {
                        Some(Kind::Word(words)) => words.to_vec(),
                        _ => cases.iter().map(|(w, _)| *w).collect(),
                    };
                    let mut all = Vec::new();
                    for w in words {
                        let more = cases.iter().find(|(c, _)| *c == w).map_or(&[][..], |(_, more)| *more);
                        let of = self.kind(&Kind::Object(more));
                        key += &format!("{tag} {w} {of};");
                        all.push(Json::object([("case", w.into()), ("type", of.into())]));
                    }
                    rest.extend([("tag", tag.into()), ("variants", Json::List(all))]);
                }
                let members = members
                    .iter()
                    .filter(|m| !matches!(m.kind, Kind::Cases(..)))
                    .map(|m| {
                        let of = self.kind(&m.kind);
                        key += &format!("{} {of} {},", m.name, m.optional);
                        let mut member = vec![("name".to_string(), m.name.into()), ("type".to_string(), of.into())];
                        if m.optional {
                            member.push(("default".into(), Json::Null));
                        }
                        Json::Object(member)
                    })
                    .collect();
                rest.push(("members", Json::List(members)));
                (key, None, rest)
            }
            // It has been told with the object that has it.
            Kind::Cases(..) => return self.kind(&Kind::NOTHING),
        };
        if let Some(name) = self.names.get(&key) {
            return name.clone();
        }
        let name = name.unwrap_or_else(|| self.names.len().to_string());
        self.names.insert(key, name.clone());
        let all = [("name".to_string(), name.clone().into())].into_iter().chain(rest.into_iter().map(|(n, v)| (n.to_string(), v)));
        self.list.push(Json::Object(all.collect()));
        name
    }
    fn order(&mut self, name: &str, takes: &'static [Member], gives: &Kind, at_once: bool) {
        let (takes, gives) = (self.kind(&Kind::Object(takes)), self.kind(gives));
        let mut o = vec![("name".to_string(), name.into()), ("meta-type".into(), "command".into()), ("arg-type".into(), takes.into()), ("ret-type".into(), gives.into())];
        if at_once {
            o.push(("allow-oob".into(), true.into()));
        }
        self.list.push(Json::Object(o));
    }
}

fn schema<E: Engine>(engine: &E) -> Json {
    let mut s = Schema { list: Vec::new(), names: HashMap::new() };
    for o in engine.orders().iter().copied().flatten() {
        s.order(o.name, o.takes, &o.gives, o.at_once);
    }
    s.order(AGREE, TAKES_AGREE, &Kind::NOTHING, false);
    s.order("query-commands", &[], &Kind::List(&NAMED), false);
    s.order("query-qmp-schema", &[], &Kind::List(&Kind::Any), false);
    for e in engine.events() {
        let has = s.kind(&Kind::Object(e.has));
        s.list.push(Json::object([("name", e.name.into()), ("meta-type", "event".into()), ("arg-type", has.into())]));
    }
    Json::List(s.list)
}

/// Everybody who listens to what happens.
#[derive(Default)]
pub struct Events(Mutex<Heard>);

#[derive(Default)]
struct Heard {
    channels: Vec<Weak<Channel>>,
    /// Of those that a guest can cause without end: when the last one went out, and the one that waits.
    slow: Vec<(String, Instant, Option<Json>)>,
}

/// One each second at most, and of those that come meanwhile only the last one.
const SLOW: &[&str] =
    &["RTC_CHANGE", "BLOCK_IO_ERROR", "WATCHDOG", "BALLOON_CHANGE", "QUORUM_REPORT_BAD", "QUORUM_FAILURE", "VSERPORT_CHANGE", "MEMORY_DEVICE_SIZE_CHANGE", "HV_BALLOON_STATUS_REPORT"];

impl Events {
    pub fn tell(&self, name: &str, data: Option<Json>) {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let time = Json::object([("seconds", now.as_secs().into()), ("microseconds", u64::from(now.subsec_micros()).into())]);
        let mut event = vec![("timestamp".to_string(), time), ("event".to_string(), name.into())];
        // Those that are of different things do not take the place of one another.
        let key = format!("{name}{}", ["id", "node-name", "qom-path"].iter().filter_map(|k| data.as_ref()?.get(k)?.text()).collect::<String>());
        event.extend(data.map(|d| ("data".to_string(), d)));
        let event = Json::Object(event);
        let mut heard = lock(&self.0);
        if SLOW.contains(&name) {
            match heard.slow.iter_mut().find(|s| s.0 == key) {
                Some(s) if s.1.elapsed().as_secs() < 1 => {
                    s.2 = Some(event);
                    return;
                }
                Some(s) => (s.1, s.2) = (Instant::now(), None),
                None => heard.slow.push((key, Instant::now(), None)),
            }
        }
        heard.send(&event);
    }
    /// Sends those that waited. It is to be called every so often; when the next one is due, if there is any.
    pub fn late(&self) -> Option<Instant> {
        let mut heard = lock(&self.0);
        let second = std::time::Duration::from_secs(1);
        let ready: Vec<Json> = heard
            .slow
            .iter_mut()
            .filter(|s| s.1.elapsed() >= second)
            .filter_map(|s| {
                let event = s.2.take()?;
                s.1 = Instant::now();
                Some(event)
            })
            .collect();
        ready.iter().for_each(|e| heard.send(e));
        heard.slow.retain(|s| s.2.is_some() || s.1.elapsed() < second);
        heard.slow.iter().filter(|s| s.2.is_some()).map(|s| s.1 + second).min()
    }
}

impl Heard {
    fn send(&mut self, event: &Json) {
        self.channels.retain(|c| c.strong_count() > 0);
        for c in self.channels.iter().filter_map(Weak::upgrade) {
            let mut out = lock(&c.out);
            if out.agreed {
                c.send(&mut out, event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    struct Toy {
        made: AtomicBool,
        gate: Mutex<Receiver<()>>,
    }
    const ORDERS: &[Order<Toy>] = &[
        Order::new("add", &[must("a", Kind::Int), may("b", Kind::U8)], Kind::Int, |_, a| Ok(a.get("a").unwrap().clone())),
        Order::new("wait", &[], Kind::NOTHING, |t: &Toy, _| {
            let _ = lock(&t.gate).recv();
            Ok(Json::Object(vec![]))
        })
        .early(),
        Order::new("now", &[], Kind::NOTHING, |_, _| Ok(Json::Object(vec![]))).early().at_once(),
        Order::new("make", &[must("type", Kind::Word(&["x", "y"])), by("type", &[("y", &[must("n", Kind::Int)])])], Kind::NOTHING, |_, _| Ok(Json::Object(vec![]))),
        Order::new("keys", &[must("keys", Kind::List(&Kind::Object(&[must("type", Kind::Word(&["x", "y"]))])))], Kind::NOTHING, |_, _| Err("no".into())),
    ];
    impl Engine for Toy {
        fn orders(&self) -> &'static [&'static [Order<Toy>]] {
            &[ORDERS]
        }
        fn events(&self) -> &'static [Event] {
            &[Event { name: "STOP", has: &[] }]
        }
        fn is_made(&self) -> bool {
            self.made.load(Ordering::Relaxed)
        }
        fn version(&self) -> Json {
            1u64.into()
        }
    }

    struct To(Sender<String>);
    impl Write for To {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.send(String::from_utf8(b.to_vec()).unwrap()).map_err(io::Error::other)?;
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    struct From1(Receiver<String>);
    impl Read for From1 {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let Ok(t) = self.0.recv() else { return Ok(0) };
            out[..t.len()].copy_from_slice(t.as_bytes());
            Ok(t.len())
        }
    }

    fn with(made: bool, talk: impl FnOnce(&dyn Fn(&str), &dyn Fn() -> String, &Toy, &Events, Sender<()>)) {
        let (gate, waits) = channel();
        let (toy, events) = (Toy { made: AtomicBool::new(made), gate: Mutex::new(waits) }, Events::default());
        let (to, from) = channel();
        let (out, heard) = channel();
        std::thread::scope(|s| {
            s.spawn(|| Channel::serve(&toy, &events, From1(from), To(out), false).unwrap());
            let get = || heard.recv_timeout(std::time::Duration::from_secs(20)).unwrap().trim_end_matches("\r\n").to_string();
            assert_eq!(get(), r#"{"QMP": {"version": 1, "capabilities": ["oob"]}}"#);
            talk(&|t| to.send(t.into()).unwrap(), &get, &toy, &events, gate);
            drop(to);
        });
    }

    #[test]
    fn each_kind_of_bad_order() {
        with(true, |say, get, _, _, _| {
            say("{'execute': 'add'}");
            assert_eq!(get(), r#"{"error": {"class": "CommandNotFound", "desc": "Expecting capabilities negotiation with 'qmp_capabilities'"}}"#);
            say("{'execute': 'qmp_capabilities', 'arguments': {'enable': ['no']}}");
            assert_eq!(get(), r#"{"error": {"class": "GenericError", "desc": "Parameter 'enable' does not accept value 'no'"}}"#);
            say("{'execute': 'qmp_capabilities', 'id': 1}");
            assert_eq!(get(), r#"{"return": {}, "id": 1}"#);
            for (order, text) in [
                ("[]", "QMP input must be a JSON object"),
                ("{}", "QMP input lacks member 'execute'"),
                ("{'execute': true}", "QMP input member 'execute' must be a string"),
                ("{'execute': 'add', 'arguments': []}", "QMP input member 'arguments' must be an object"),
                ("{'execute': 'add', 'extra': 1}", "QMP input member 'extra' is unexpected"),
                ("{'exec-oob': 'now'}", "QMP input member 'exec-oob' is unexpected"),
                ("{'execute': 'add'}", "Parameter 'a' is missing"),
                ("{'execute': 'add', 'arguments': {'a': 1, 'c': 1}}", "Parameter 'c' is unexpected"),
                ("{'execute': 'add', 'arguments': {'a': 1.5}}", "Invalid parameter type for 'a', expected: integer"),
                ("{'execute': 'add', 'arguments': {'a': 1, 'b': 256}}", "Parameter 'b' expects uint8_t"),
                ("{'execute': 'make', 'arguments': {'type': 'y'}}", "Parameter 'n' is missing"),
                ("{'execute': 'make', 'arguments': {'type': 'x', 'n': 1}}", "Parameter 'n' is unexpected"),
                ("{'execute': 'keys', 'arguments': {'keys': 1}}", "Invalid parameter type for 'keys', expected: array"),
                ("{'execute': 'keys', 'arguments': {'keys': [1]}}", "Invalid parameter type for 'keys[0]', expected: object"),
                ("{'execute': 'keys', 'arguments': {'keys': [{'type': 'x'}, {}]}}", "Parameter 'keys[1].type' is missing"),
                ("{'execute': 'keys', 'arguments': {'keys': [{'type': 'z'}]}}", "Parameter 'type' does not accept value 'z'"),
                ("{'execute': 'keys', 'arguments': {'keys': []}}", "no"),
                ("{'a' 1}", "JSON parse error, missing : in object pair"),
            ] {
                say(order);
                assert_eq!(get(), format!(r#"{{"error": {{"class": "GenericError", "desc": "{text}"}}}}"#), "{order}");
            }
            say("{'execute': 'no-such', 'id': [1]}{'execute': 'qmp_capabilities'}{'execute': 'add', 'arguments': {'a': -7}}");
            assert_eq!(get(), r#"{"error": {"class": "CommandNotFound", "desc": "The command no-such has not been found"}, "id": [1]}"#);
            assert!(get().contains("already complete"));
            assert_eq!(get(), r#"{"return": -7}"#);
        });
    }

    #[test]
    fn one_out_of_its_turn_goes_first() {
        with(false, |say, get, toy, events, gate| {
            events.tell("STOP", None);
            say("{'execute': 'qmp_capabilities', 'arguments': {'enable': ['oob']}}");
            assert_eq!(get(), r#"{"return": {}}"#);
            say("{'execute': 'wait', 'id': 1}{'execute': 'nothing', 'id': 2}{'exec-oob': 'now', 'id': 3}{'exec-oob': 'wait', 'id': 4}");
            assert_eq!(get(), r#"{"return": {}, "id": 3}"#);
            assert_eq!(get(), r#"{"error": {"class": "GenericError", "desc": "The command wait does not support OOB"}, "id": 4}"#);
            events.tell("STOP", None);
            assert!(get().ends_with(r#", "event": "STOP"}"#));
            gate.send(()).unwrap();
            assert_eq!(get(), r#"{"return": {}, "id": 1}"#);
            assert!(get().contains("nothing has not been found"));
            say("{'execute': 'add', 'arguments': {}}");
            assert!(get().contains("The command 'add' is permitted only after machine initialization has completed"));
            toy.made.store(true, Ordering::Relaxed);
            say("{'execute': 'add', 'arguments': {}}");
            assert!(get().contains("'a' is missing"));
        });
    }

    #[test]
    fn what_it_says_of_itself() {
        with(true, |say, get, _, events, _| {
            say("{'execute': 'qmp_capabilities'}{'execute': 'query-qmp-schema'}");
            get();
            let said = get();
            let mut found = Vec::new();
            Reader::new().feed(said.as_bytes(), &mut |f| found.push(f.unwrap()));
            let Some(Json::List(list)) = found[0].get("return") else { panic!("{said}") };
            let names: Vec<&str> = list.iter().map(|o| o.get("name").unwrap().text().unwrap()).collect();
            assert!(["add", "wait", "STOP", "query-qmp-schema", "int"].iter().all(|n| names.iter().filter(|m| m == &n).count() == 1), "{names:?}");
            // Every type that is named is there.
            for o in list {
                for k in ["arg-type", "ret-type", "element-type"] {
                    assert!(o.get(k).is_none_or(|t| names.contains(&t.text().unwrap())));
                }
            }
            assert!(said.contains(r#""tag": "type", "variants": [{"case": "x", "type": "#), "{said}");
            // Many at once of those that a guest causes: the first one, and later the last one.
            for n in 0..5u64 {
                events.tell("WATCHDOG", Some(Json::object([("n", n.into())])));
            }
            assert!(get().ends_with(r#""data": {"n": 0}}"#));
            let at = events.late().unwrap();
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            assert_eq!(events.late(), None);
            assert!(get().ends_with(r#""data": {"n": 4}}"#));
        });
    }
}
