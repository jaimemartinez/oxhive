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
//! What each order takes and gives is in the tables of `orders/`, which `build.rs` turns into the statics of [`orders`] and [`events`]. The checks and `query-qmp-schema` come out of the same line, so
//! what the program says of itself is what it does. An [`Order`] adds to it the function that does it.
use crate::files::{self, Brings, Named};
use crate::json::{self, Json, Object, Reader, object};
use oxhive_blocks::options::number;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Write};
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
    I16,
    I32,
    U8,
    U16,
    U32,
    /// Of 64 bits without a sign, also for a size.
    Size,
    Number,
    Null,
    Any,
    /// One of these words.
    Word(&'static [Word]),
    List(&'static Kind),
    Object(&'static Fields),
    /// The one that fits with what comes, and what is said that was expected if none does.
    Either(&'static str, &'static [Kind]),
}

#[derive(Clone, Copy, Debug)]
pub struct Word {
    pub name: &'static str,
    pub is: Marks,
}

/// `deprecated`, `unstable`, or what it can do.
pub type Marks = &'static [&'static str];

/// What an object has.
#[derive(Clone, Copy, Debug)]
pub struct Fields {
    pub members: &'static [Member],
    /// The member that chooses, and what else there is with each of its words. One that is not here adds nothing.
    pub by: Option<(&'static str, &'static [(&'static str, &'static Fields)])>,
    pub is: Marks,
}

#[derive(Clone, Copy, Debug)]
pub struct Member {
    pub name: &'static str,
    pub kind: Kind,
    pub optional: bool,
    pub is: Marks,
}

/// All that is said of an order.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub name: &'static str,
    pub takes: Kind,
    pub gives: Kind,
    /// It may be given with `exec-oob`: then it does not wait for those before it, and nothing in it may wait.
    pub at_once: bool,
    /// It may be given before the machine is made.
    pub early: bool,
    /// What it takes besides is not in the schema, and whoever carries it out looks at it.
    pub more: bool,
    pub is: Marks,
    /// The architectures that have it. If it is empty, all.
    pub only: &'static [&'static str],
}

/// An event, and what it says.
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub name: &'static str,
    pub has: Kind,
}

static EMPTY: Fields = Fields { members: &[], by: None, is: &[] };

include!(concat!(env!("OUT_DIR"), "/orders.rs"));

/// Where a value is.
#[derive(Clone, Copy)]
enum At<'a> {
    Top,
    Member(&'a At<'a>, &'a str),
    Place(&'a At<'a>, usize),
}

impl At<'_> {
    /// Its name alone. One of a list has none.
    fn own(&self) -> &str {
        if let At::Member(_, name) = self { name } else { "null" }
    }
    /// The way to it: `a[1].b`, or `a.1.b` in an option.
    fn whole(&self, texts: bool) -> String {
        match self {
            At::Top => String::new(),
            At::Member(At::Top, name) => name.to_string(),
            At::Member(up, name) => format!("{}.{name}", up.whole(texts)),
            At::Place(up, n) if texts => format!("{}.{n}", up.whole(texts)),
            At::Place(up, n) => format!("{}[{n}]", up.whole(texts)),
        }
    }
}

impl Fields {
    fn fit(&self, of: &mut Object, at: &At, texts: bool) -> Result<(), Fault> {
        let mut known = Vec::new();
        let mut now = Some(self);
        while let Some(f) = now {
            for m in f.members {
                let here = At::Member(at, m.name);
                match of.get_mut(m.name) {
                    Some(v) => m.kind.fit(v, &here, texts)?,
                    None if m.optional => {}
                    None => return Err(format!("Parameter '{}' is missing", here.whole(texts)).into()),
                }
                known.push(m.name);
            }
            now = f.by.and_then(|(tag, cases)| {
                let word = of.get(tag)?.text()?;
                cases.iter().find(|(c, _)| *c == word).map(|(_, f)| *f)
            });
        }
        match of.iter().find(|(n, _)| !known.contains(n)) {
            Some((n, _)) => Err(format!("Parameter '{}' is unexpected", At::Member(at, n).whole(texts)).into()),
            None => Ok(()),
        }
    }
}

impl Kind {
    pub const NOTHING: Kind = Kind::Object(&EMPTY);

    /// How JSON calls it.
    fn json(&self) -> &'static str {
        match self {
            Kind::Text | Kind::Word(_) => "string",
            Kind::Yes => "boolean",
            Kind::Int | Kind::I16 | Kind::I32 | Kind::U8 | Kind::U16 | Kind::U32 | Kind::Size => "integer",
            Kind::Number => "number",
            Kind::Null => "null",
            Kind::List(_) => "array",
            Kind::Object(_) => "object",
            Kind::Any | Kind::Either(..) => "value",
        }
    }

    /// Whether a value is of its type in JSON.
    fn like(&self, value: &Json) -> bool {
        match value {
            Json::Null => matches!(self, Kind::Null),
            Json::Bool(_) => matches!(self, Kind::Yes),
            Json::Int(_) | Json::Uint(_) => matches!(self.json(), "integer" | "number"),
            Json::Double(_) => matches!(self, Kind::Number),
            Json::Text(_) => matches!(self, Kind::Text | Kind::Word(_)),
            Json::List(_) => matches!(self, Kind::List(_)),
            Json::Object(_) => matches!(self, Kind::Object(_)),
        }
    }

    /// Looks at all that an object has. `texts`: it comes from an option, where every value is a text, and each one becomes what it should be.
    pub fn look(&self, of: &mut Object, texts: bool) -> Result<(), Fault> {
        match self {
            Kind::Object(fields) => fields.fit(of, &At::Top, texts),
            _ => Err("it is not an object".into()),
        }
    }

    fn fit(&self, value: &mut Json, at: &At, texts: bool) -> Result<(), Fault> {
        let expects = |name: &str, what: &str| -> Result<(), Fault> { Err(format!("Parameter '{name}' expects {what}").into()) };
        // A number of fewer bits than those that come.
        let short = |n: Option<i64>, what: &str, least: i64, most: i64| if n.is_some_and(|n| (least..=most).contains(&n)) { Ok(()) } else { expects(at.own(), what) };
        match (self, &mut *value) {
            (Kind::Any, _) => return Ok(()),
            (Kind::List(of), Json::List(all)) => return all.iter_mut().enumerate().try_for_each(|(n, v)| of.fit(v, &At::Place(at, n), texts)),
            (Kind::Object(fields), Json::Object(o)) => return fields.fit(o, at, texts),
            (Kind::Either(called, kinds), v) => {
                return match kinds.iter().find(|k| k.like(v)) {
                    Some(k) => k.fit(v, at, texts),
                    None => Err(format!("Invalid parameter type for '{}', expected: {called}", at.own()).into()),
                };
            }
            (Kind::Word(words), Json::Text(t)) => {
                return if words.iter().any(|w| w.name == *t) { Ok(()) } else { Err(format!("Parameter '{}' does not accept value '{t}'", at.own()).into()) };
            }
            (Kind::List(_) | Kind::Object(_) | Kind::Text, _) => {}
            (_, Json::Text(t)) if texts => {
                let t = std::mem::take(t);
                *value = match self.read(&t) {
                    Some(v) => v,
                    None => {
                        let what = match self {
                            Kind::Yes => "'on' or 'off'",
                            Kind::Int | Kind::I16 | Kind::I32 => "integer",
                            Kind::Number | Kind::Null => return self.wrong(at, texts),
                            _ => "uint64",
                        };
                        return expects(&at.whole(texts), what);
                    }
                };
            }
            _ => {}
        }
        match (self, &mut *value) {
            (Kind::I16, Json::Int(n)) => short(Some(*n), "int16_t", i16::MIN.into(), i16::MAX.into()),
            (Kind::I32, Json::Int(n)) => short(Some(*n), "int32_t", i32::MIN.into(), i32::MAX.into()),
            (Kind::U8 | Kind::U16 | Kind::U32, v @ (Json::Int(_) | Json::Uint(_))) => {
                let n = if let Json::Int(n) = v { Some(*n) } else { None };
                match self {
                    Kind::U8 => short(n, "uint8_t", 0, u8::MAX.into()),
                    Kind::U16 => short(n, "uint16_t", 0, u16::MAX.into()),
                    _ => short(n, "uint32_t", 0, u32::MAX.into()),
                }
            }
            (Kind::Size, v @ Json::Int(_)) => {
                // Some send a -1 as a mark.
                if let Json::Int(n @ ..0) = v {
                    *v = (*n as u64).into();
                }
                Ok(())
            }
            (Kind::U8 | Kind::U16 | Kind::U32 | Kind::Size, v) if !self.like(v) && !texts => expects(&at.whole(texts), "uint64"),
            (Kind::Int | Kind::I16 | Kind::I32, Json::Uint(_)) => self.wrong(at, texts),
            (_, Json::List(_) | Json::Object(_)) if texts && !matches!(self, Kind::List(_) | Kind::Object(_)) => Err(format!("Parameters '{}.*' are unexpected", at.whole(texts)).into()),
            (_, v) if self.like(v) => Ok(()),
            _ => self.wrong(at, texts),
        }
    }

    fn wrong(&self, at: &At, texts: bool) -> Result<(), Fault> {
        Err(format!("Invalid parameter type for '{}', expected: {}", at.whole(texts), self.json()).into())
    }

    /// What a text of an option says. How many bits it may have is looked at later.
    fn read(&self, text: &str) -> Option<Json> {
        Some(match self {
            Kind::Yes => number::yes(text)?.into(),
            Kind::Int | Kind::I16 | Kind::I32 => number::signed(text).ok()?.into(),
            Kind::Size => number::bytes(text).or_else(|_| number::whole(text)).ok()?.into(),
            Kind::Number => text.trim_start().parse().ok().filter(|n: &f64| n.is_finite())?.into(),
            Kind::Null => text.is_empty().then_some(Json::Null)?,
            _ => number::whole(text).ok()?.into(),
        })
    }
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
        object([("class", self.class.into()), ("desc", self.text.into())])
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

/// An order that is carried out here.
pub struct Order<E: 'static> {
    /// One, or several for architectures that differ.
    pub shapes: &'static [Shape],
    /// Its arguments have been looked at.
    pub run: fn(&E, &Object) -> Result<Json, Fault>,
    /// What it cannot do yet, if it is not whole. It has to refuse that before it changes anything.
    pub lacks: Option<&'static str>,
}

impl<E> Order<E> {
    pub const fn new(shapes: &'static [Shape], run: fn(&E, &Object) -> Result<Json, Fault>) -> Self {
        Order { shapes, run, lacks: None }
    }
    /// One that is not whole.
    pub const fn lacking(shapes: &'static [Shape], what: &'static str, run: fn(&E, &Object) -> Result<Json, Fault>) -> Self {
        Order { shapes, run, lacks: Some(what) }
    }
}

/// How it is in an architecture, if it is there.
pub fn shape(all: &'static [Shape], architecture: &str) -> Option<&'static Shape> {
    all.iter().find(|s| s.only.is_empty() || s.only.contains(&architecture))
}

/// What gives the orders their meaning.
pub trait Engine: Send + Sync + Sized + 'static {
    /// In as many tables as there are who write them. One that is not here is not in the schema either.
    fn orders(&self) -> &'static [&'static [Order<Self>]];
    fn events(&self) -> &'static [&'static Event];
    /// As QEMU calls it: `x86_64`, `aarch64`...
    fn architecture(&self) -> &str;
    fn is_made(&self) -> bool;
    /// The version, as `query-version` gives it.
    fn version(&self) -> Json;
    /// After each answer has been sent: the one that ends the program ends it here.
    fn answered(&self) {}
}

/// Those of a machine, each one as it is there.
fn known<E: Engine>(engine: &E) -> impl Iterator<Item = (&'static Shape, &'static Order<E>)> {
    let architecture = engine.architecture();
    engine.orders().iter().copied().flatten().filter_map(move |o| Some((shape(o.shapes, architecture)?, o)))
}

/// These speak of the table itself, or of the channel.
pub static OWN: [&Shape; 3] = [&orders::QMP_CAPABILITIES[0], &orders::QUERY_COMMANDS[0], &orders::QUERY_QMP_SCHEMA[0]];

const AGREE: &str = "qmp_capabilities";
/// How many orders wait their turn in one channel.
const WAITING: usize = 8;

/// One program that gives orders.
pub struct Channel {
    pretty: bool,
    out: Mutex<Out>,
    /// It may give orders out of their turn.
    out_of_turn: AtomicBool,
    /// Open files that it has given a name.
    named: Named,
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
        let mut line = if self.pretty { json::lines(what) } else { json::line(what) };
        line.push_str("\r\n");
        if !out.broken && out.to.write_all(line.as_bytes()).and_then(|()| out.to.flush()).is_err() {
            out.broken = true;
        }
    }

    /// Serves whoever is at the other end until it closes.
    pub fn serve<E: Engine>(engine: &E, events: &Events, from: impl Brings + Send, to: impl Write + Send + 'static, pretty: bool) -> io::Result<()> {
        let me = Arc::new(Channel { pretty, out: Mutex::new(Out { to: Box::new(to), agreed: false, broken: false }), out_of_turn: AtomicBool::new(false), named: Named::default() });
        lock(&events.0).channels.push(Arc::downgrade(&me));
        let hello = object([("QMP", object([("version", engine.version()), ("capabilities", Json::List(vec!["oob".into()]))]))]);
        me.send(&mut lock(&me.out), &hello);
        std::thread::scope(|s| {
            let (turn, next) = sync_channel::<(Result<Json, String>, Vec<File>)>(WAITING);
            let worker = &me;
            s.spawn(move || {
                for (order, files) in next {
                    files::with(files, &worker.named, || worker.carry_out(engine, order));
                }
            });
            let mut reader = Reader::new();
            let mut from = from;
            let (mut bytes, mut came) = (vec![0; 1 << 16], Vec::new());
            loop {
                let n = match from.read(&mut bytes) {
                    Ok(0) => return Ok(()),
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                reader.push(&bytes[..n]);
                came.append(&mut from.files());
                let all: Vec<_> = std::iter::from_fn(|| reader.next()).collect();
                // What is read at once ends where files came, so they are of the last order that is there, or of the one that has only begun.
                let last = all.len().checked_sub(1).filter(|_| reader.is_between());
                for (n, found) in all.into_iter().enumerate() {
                    let found = found.map_err(|e| e.to_string());
                    let files = if last == Some(n) { std::mem::take(&mut came) } else { Vec::new() };
                    let now = me.out_of_turn.load(Ordering::Acquire) && found.as_ref().ok().and_then(Json::object).is_some_and(|o| o.has("exec-oob") && !o.has("execute"));
                    if now {
                        files::with(files, &me.named, || me.carry_out(engine, found));
                    } else {
                        // It waits here when there are too many, and so does whoever sends them.
                        let _ = turn.send((found, files));
                    }
                }
            }
        })
    }

    fn carry_out<E: Engine>(&self, engine: &E, order: Result<Json, String>) {
        let (result, id, agrees) = match order {
            Ok(Json::Object(mut o)) => (self.dispatch(engine, &mut o), o.take("id"), o.get("execute").and_then(Json::text) == Some(AGREE)),
            Ok(_) => (Err("QMP input must be a JSON object".into()), None, false),
            Err(text) => (Err(text.into()), None, false),
        };
        let well = result.is_ok();
        let answer = match result {
            Ok(v) => ("return", v),
            Err(f) => ("error", f.json()),
        };
        {
            let mut out = lock(&self.out);
            self.send(&mut out, &object([answer].into_iter().chain(id.map(|id| ("id", id)))));
            // No event goes before this answer.
            out.agreed |= agrees && well;
        }
        engine.answered();
    }

    fn dispatch<E: Engine>(&self, engine: &E, order: &mut Object) -> Result<Json, Fault> {
        let oob = self.out_of_turn.load(Ordering::Acquire);
        let mut name: Option<(&str, &str)> = None;
        for (member, value) in order.iter() {
            match member {
                "execute" | "exec-oob" if member == "execute" || oob => {
                    let Some(text) = value.text() else { return Err(format!("QMP input member '{member}' must be a string").into()) };
                    if let Some((other, _)) = name {
                        return Err(format!("QMP input member '{member}' clashes with '{other}'").into());
                    }
                    name = Some((member, text));
                }
                "arguments" if value.object().is_none() => return Err("QMP input member 'arguments' must be an object".into()),
                "arguments" | "id" => {}
                _ => return Err(format!("QMP input member '{member}' is unexpected").into()),
            }
        }
        let Some((how, name)) = name else { return Err("QMP input lacks member 'execute'".into()) };
        let (at_once, name) = (how == "exec-oob", name.to_string());
        let mut arguments = match order.get_mut("arguments") {
            Some(Json::Object(o)) => std::mem::take(o),
            _ => Object::new(),
        };
        let agreed = lock(&self.out).agreed;
        let unknown = |text: String| Err(Fault::new("CommandNotFound", text));
        if name == AGREE {
            if agreed {
                return unknown("Capabilities negotiation is already complete, command ignored".into());
            }
            OWN[0].takes.look(&mut arguments, false)?;
            // There is only that one.
            let wants = arguments.get("enable").and_then(Json::list).is_some_and(|l| !l.is_empty());
            self.out_of_turn.store(wants, Ordering::Release);
            return Ok(Object::new().into());
        }
        if !agreed {
            return unknown(format!("Expecting capabilities negotiation with '{AGREE}'"));
        }
        call(engine, &name, arguments, at_once)
    }
}

/// Gives an order from inside. `at_once`: out of its turn.
pub fn call<E: Engine>(engine: &E, name: &str, mut arguments: Object, at_once: bool) -> Result<Json, Fault> {
    let own = OWN.iter().find(|s| s.name == name).map(|s| (*s, None));
    let Some((shape, order)) = own.or_else(|| known(engine).find(|(s, _)| s.name == name).map(|(s, o)| (s, Some(o)))) else {
        return Err(Fault::new("CommandNotFound", format!("The command {name} has not been found")));
    };
    if at_once && !shape.at_once {
        return Err(format!("The command {name} does not support OOB").into());
    }
    if !engine.is_made() && !shape.early {
        return Err(format!("The command '{name}' is permitted only after machine initialization has completed").into());
    }
    let others = match shape.takes {
        Kind::Object(f) if shape.more => arguments.take_all(|k| !f.members.iter().any(|m| m.name == k)),
        _ => Vec::new(),
    };
    shape.takes.look(&mut arguments, false)?;
    for (k, v) in others {
        arguments.set(&k, v);
    }
    let answer = match order {
        Some(o) => (o.run)(engine, &arguments)?,
        None if name == "query-commands" => {
            let all = OWN.iter().copied().chain(known(engine).map(|(s, _)| s));
            Json::List(all.map(|s| object([("name", s.name.into())])).collect())
        }
        None => schema(engine),
    };
    // What it says that it gives is what it gives.
    debug_assert_eq!(shape.gives.fit(&mut answer.clone(), &At::Member(&At::Top, "return"), false), Ok(()), "{name}: {}", json::line(&answer));
    Ok(answer)
}

/// The answer to `query-qmp-schema`: every order and event, and the types that they reach.
#[derive(Default)]
struct Schema {
    list: Vec<Json>,
    /// The numbers that they have, by where they are.
    numbers: HashMap<usize, String>,
    /// Those that have a name.
    named: HashSet<String>,
}

fn marks(is: Marks) -> Option<(&'static str, Json)> {
    (!is.is_empty()).then(|| ("features", Json::List(is.iter().map(|w| (*w).into()).collect())))
}

impl Schema {
    fn add<'a>(&mut self, name: &str, meta: &str, rest: impl IntoIterator<Item = (&'a str, Json)>) {
        self.list.push(object([("name", name.into()), ("meta-type", meta.into())].into_iter().chain(rest)));
    }
    /// Its number, and whether it is new.
    fn number<T: ?Sized>(&mut self, what: &'static T) -> (String, bool) {
        let next = self.numbers.len().to_string();
        let at = std::ptr::from_ref(what).cast::<u8>() as usize;
        let n = self.numbers.entry(at).or_insert_with(|| next.clone()).clone();
        let new = n == next;
        (n, new)
    }
    fn fields(&mut self, fields: &'static Fields) -> String {
        let (n, new) = self.number(fields);
        if !new {
            return n;
        }
        let members = fields.members.iter().map(|m| {
            let of = self.kind(&m.kind);
            object([("name", m.name.into()), ("type", of.into())].into_iter().chain(m.optional.then_some(("default", Json::Null))).chain(marks(m.is)))
        });
        let mut rest = vec![("members", Json::List(members.collect()))];
        if let Some((tag, cases)) = fields.by {
            let Some(Kind::Word(words)) = fields.members.iter().find(|m| m.name == tag).map(|m| m.kind) else { unreachable!("{tag} chooses, and has no words") };
            let all = words.iter().map(|w| {
                let of = self.fields(cases.iter().find(|(c, _)| *c == w.name).map_or(&EMPTY, |(_, f)| *f));
                object([("case", w.name.into()), ("type", of.into())])
            });
            rest.extend([("variants", Json::List(all.collect())), ("tag", tag.into())]);
        }
        self.add(&n, "object", rest.into_iter().chain(marks(fields.is)));
        n
    }
    fn kind(&mut self, kind: &'static Kind) -> String {
        let (name, json) = match kind {
            Kind::Text => ("str", "string"),
            Kind::Yes => ("bool", "boolean"),
            Kind::Int | Kind::I16 | Kind::I32 | Kind::U8 | Kind::U16 | Kind::U32 | Kind::Size => ("int", "int"),
            Kind::Number => ("number", "number"),
            Kind::Null => ("null", "null"),
            Kind::Any => ("any", "value"),
            Kind::Word(words) => {
                let (n, new) = self.number(*words);
                if new {
                    let members = words.iter().map(|w| object([("name", w.name.into())].into_iter().chain(marks(w.is)))).collect();
                    let values = words.iter().map(|w| w.name.into()).collect();
                    self.add(&n, "enum", [("members", Json::List(members)), ("values", Json::List(values))]);
                }
                return n;
            }
            Kind::List(of) => {
                let of = self.kind(of);
                let name = format!("[{of}]");
                if self.named.insert(name.clone()) {
                    self.add(&name, "array", [("element-type", of.into())]);
                }
                return name;
            }
            Kind::Object(fields) => return self.fields(fields),
            Kind::Either(_, kinds) => {
                let (n, new) = self.number(*kinds);
                if new {
                    let members = kinds.iter().map(|k| object([("type", self.kind(k).into())])).collect();
                    self.add(&n, "alternate", [("members", Json::List(members))]);
                }
                return n;
            }
        };
        if self.named.insert(name.into()) {
            self.add(name, "builtin", [("json-type", json.into())]);
        }
        name.into()
    }
}

fn schema<E: Engine>(engine: &E) -> Json {
    let mut s = Schema::default();
    for o in OWN.iter().copied().chain(known(engine).map(|(s, _)| s)) {
        let (takes, gives) = (s.kind(&o.takes), s.kind(&o.gives));
        let rest = [("arg-type", takes.into()), ("ret-type", gives.into())];
        s.add(o.name, "command", rest.into_iter().chain(o.at_once.then_some(("allow-oob", true.into()))).chain(marks(o.is)));
    }
    for e in engine.events().iter().copied() {
        let has = s.kind(&e.has);
        s.add(e.name, "event", [("arg-type", has.into())]);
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
        let time = object([("seconds", now.as_secs().into()), ("microseconds", now.subsec_micros().into())]);
        // Those that are of different things do not take the place of one another.
        let has = data.as_ref().and_then(Json::object);
        let key = format!("{name}{}", ["id", "node-name", "qom-path"].iter().filter_map(|k| has?.get(k)?.text()).collect::<String>());
        let event = object([("timestamp", time), ("event", name.into())].into_iter().chain(data.map(|d| ("data", d))));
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
    use std::io::Read;
    use std::sync::mpsc::{Receiver, Sender, channel};

    struct Toy {
        made: AtomicBool,
        gate: Mutex<Receiver<()>>,
    }
    const fn must(name: &'static str, kind: Kind) -> Member {
        Member { name, kind, optional: false, is: &[] }
    }
    const fn all(members: &'static [Member]) -> Fields {
        Fields { members, by: None, is: &[] }
    }
    const fn order(name: &'static str, takes: &'static Fields, gives: Kind, early: bool) -> Shape {
        Shape { name, takes: Kind::Object(takes), gives, at_once: false, early, more: false, is: &[], only: &[] }
    }
    static WORDS: [Word; 2] = [Word { name: "x", is: &[] }, Word { name: "y", is: &["unstable"] }];
    static ADD: Fields = all(&[must("a", Kind::Int), Member { optional: true, is: &["deprecated"], ..must("b", Kind::U8) }]);
    static MORE: Fields = all(&[must("n", Kind::Int)]);
    static MAKE: Fields = Fields { by: Some(("type", &[("y", &MORE)])), ..all(&[must("type", Kind::Word(&WORDS))]) };
    static KEY: Fields = all(&[must("type", Kind::Word(&WORDS))]);
    static KEYS: Fields = all(&[must("keys", Kind::List(&Kind::Object(&KEY)))]);
    static PLACE: Fields = all(&[must("a", Kind::Int)]);
    /// It has itself inside.
    static NEST: Fields = all(&[Member { optional: true, ..must("in", Kind::Either("NestOrName", &NESTS)) }]);
    static NESTS: [Kind; 2] = [Kind::Object(&NEST), Kind::Text];
    const ORDERS: &[Order<Toy>] = &[
        Order::new(const { &[order("add", &ADD, Kind::Int, false)] }, |_, a| Ok(a.get("a").unwrap().clone())),
        Order::new(const { &[order("wait", &EMPTY, Kind::NOTHING, true)] }, |t: &Toy, _| {
            let _ = lock(&t.gate).recv();
            Ok(json::nothing())
        }),
        Order::new(const { &[Shape { at_once: true, ..order("now", &EMPTY, Kind::NOTHING, true) }] }, |_, _| Ok(json::nothing())),
        Order::new(const { &[order("make", &MAKE, Kind::NOTHING, false)] }, |_, _| Ok(json::nothing())),
        Order::new(const { &[order("keys", &KEYS, Kind::NOTHING, false)] }, |_, _| Err("no".into())),
        Order::new(const { &[Shape { more: true, ..order("open", &PLACE, Kind::NOTHING, false) }] }, |_, a| Err(format!("{:?}", a.iter().map(|(k, _)| k).collect::<Vec<_>>()).into())),
        Order::new(const { &[order("nest", &NEST, Kind::NOTHING, false)] }, |_, _| Ok(json::nothing())),
        Order::new(const { &[Shape { only: &["rx"], ..order("elsewhere", &EMPTY, Kind::NOTHING, false) }] }, |_, _| Ok(json::nothing())),
        Order::new(const { &[Shape { only: &["rx"], ..order("both", &EMPTY, Kind::Int, false) }, Shape { only: &["toy"], ..order("both", &EMPTY, Kind::Text, false) }] }, |_, _| Ok("here".into())),
    ];
    impl Engine for Toy {
        fn orders(&self) -> &'static [&'static [Order<Toy>]] {
            &[ORDERS]
        }
        fn events(&self) -> &'static [&'static Event] {
            const { &[&events::STOP] }
        }
        fn architecture(&self) -> &str {
            "toy"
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
    impl Brings for From1 {}
    impl Read for From1 {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let Ok(t) = self.0.recv() else { return Ok(0) };
            out[..t.len()].copy_from_slice(t.as_bytes());
            Ok(t.len())
        }
    }

    fn is(got: &str, wanted: &str) {
        let read = |t: &str| json::parse(t.as_bytes()).unwrap_or_else(|e| panic!("{t}: {e}"));
        assert_eq!(read(got), read(wanted), "{got}");
    }

    fn with(made: bool, talk: impl FnOnce(&dyn Fn(&str), &dyn Fn() -> String, &Toy, &Events, Sender<()>)) {
        let (gate, waits) = channel();
        let (toy, events) = (Toy { made: AtomicBool::new(made), gate: Mutex::new(waits) }, Events::default());
        let (to, from) = channel();
        let (out, heard) = channel();
        std::thread::scope(|s| {
            s.spawn(|| Channel::serve(&toy, &events, From1(from), To(out), false).unwrap());
            let get = || heard.recv_timeout(std::time::Duration::from_secs(20)).unwrap().trim_end_matches("\r\n").to_string();
            is(&get(), r#"{"QMP": {"version": 1, "capabilities": ["oob"]}}"#);
            talk(&|t| to.send(t.into()).unwrap(), &get, &toy, &events, gate);
            drop(to);
        });
    }

    #[test]
    fn each_kind_of_bad_order() {
        with(true, |say, get, _, _, _| {
            say("{'execute': 'add'}");
            is(&get(), r#"{"error": {"class": "CommandNotFound", "desc": "Expecting capabilities negotiation with 'qmp_capabilities'"}}"#);
            say("{'execute': 'qmp_capabilities', 'arguments': {'enable': ['no']}}");
            is(&get(), r#"{"error": {"class": "GenericError", "desc": "Parameter 'null' does not accept value 'no'"}}"#);
            say("{'execute': 'qmp_capabilities', 'id': 1}");
            is(&get(), r#"{"return": {}, "id": 1}"#);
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
                ("{'execute': 'open'}", "Parameter 'a' is missing"),
                ("{'execute': 'open', 'arguments': {'c': 1, 'a': 2}}", "[\\\"a\\\", \\\"c\\\"]"),
                ("{'execute': 'nest', 'arguments': {'in': {'in': 1}}}", "Invalid parameter type for 'in', expected: NestOrName"),
                ("{'execute': 'nest', 'arguments': {'in': {'in': {'on': 1}}}}", "Parameter 'in.in.on' is unexpected"),
                ("{'a' 1}", "JSON parse error, missing : in object pair"),
            ] {
                say(order);
                is(&get(), &format!(r#"{{"error": {{"class": "GenericError", "desc": "{text}"}}}}"#));
            }
            say("{'execute': 'both'}{'execute': 'elsewhere'}");
            is(&get(), r#"{"return": "here"}"#);
            assert!(get().contains("elsewhere has not been found"));
            say("{'execute': 'no-such', 'id': [1]}{'execute': 'qmp_capabilities'}{'execute': 'add', 'arguments': {'a': -7}}");
            is(&get(), r#"{"error": {"class": "CommandNotFound", "desc": "The command no-such has not been found"}, "id": [1]}"#);
            assert!(get().contains("already complete"));
            is(&get(), r#"{"return": -7}"#);
        });
    }

    /// Different on purpose: the original answers `inf`, and that is no JSON.
    #[test]
    fn a_number_too_large_is_refused() {
        with(true, |say, get, _, _, _| {
            say("{'execute': 'qmp_capabilities'}");
            is(&get(), r#"{"return": {}}"#);
            for bad in ["1E400", "-1e999"] {
                say(&format!("{{'execute': 'both', 'id': [{bad}]}}"));
                is(&get(), &format!(r#"{{"error": {{"class": "GenericError", "desc": "JSON parse error, stray '{bad}'"}}}}"#));
                // Nothing of it is left for the next one, and the largest that there is comes back.
                say("{'execute': 'both', 'id': [1.7976931348623157e308, 18446744073709551615, -9223372036854775808]}");
                is(&get(), r#"{"return": "here", "id": [1.7976931348623157e308, 18446744073709551615, -9223372036854775808]}"#);
            }
        });
    }

    #[test]
    fn one_out_of_its_turn_goes_first() {
        with(false, |say, get, toy, events, gate| {
            events.tell("STOP", None);
            say("{'execute': 'qmp_capabilities', 'arguments': {'enable': ['oob']}}");
            is(&get(), r#"{"return": {}}"#);
            say("{'execute': 'wait', 'id': 1}{'execute': 'nothing', 'id': 2}{'exec-oob': 'now', 'id': 3}{'exec-oob': 'wait', 'id': 4}");
            is(&get(), r#"{"return": {}, "id": 3}"#);
            is(&get(), r#"{"error": {"class": "GenericError", "desc": "The command wait does not support OOB"}, "id": 4}"#);
            events.tell("STOP", None);
            assert!(get().contains(r#""event": "STOP""#));
            gate.send(()).unwrap();
            is(&get(), r#"{"return": {}, "id": 1}"#);
            assert!(get().contains("nothing has not been found"));
            say("{'execute': 'add', 'arguments': {}}");
            assert!(get().contains("The command 'add' is permitted only after machine initialization has completed"));
            toy.made.store(true, Ordering::Relaxed);
            say("{'execute': 'add', 'arguments': {}}");
            assert!(get().contains("'a' is missing"));
        });
    }

    /// Every type that a schema names is there, and each name once.
    fn whole(schema: &Json) -> &[Json] {
        let list = schema.list().unwrap();
        let text = |o: &Json, k: &str| o.get(k).and_then(Json::text).map(String::from);
        let names: HashSet<String> = list.iter().map(|o| text(o, "name").unwrap()).collect();
        assert_eq!(names.len(), list.len());
        for o in list {
            let inside = ["members", "variants"].iter().filter_map(|k| o.get(k)?.list()).flatten();
            for t in ["arg-type", "ret-type", "element-type"].iter().filter_map(|k| text(o, k)).chain(inside.filter_map(|m| text(m, "type"))) {
                assert!(names.contains(&t), "{t} of {}", json::line(o));
            }
        }
        list
    }

    /// The tables themselves: all that they name is there, whoever has it.
    #[test]
    fn all_the_tables_hold() {
        let mut s = Schema::default();
        for o in orders::ALL.iter().copied().flatten() {
            assert!(matches!(o.takes, Kind::Object(_)), "{}", o.name);
            s.kind(&o.takes);
            s.kind(&o.gives);
        }
        for e in events::ALL.iter().copied() {
            s.kind(&e.has);
        }
        assert!(whole(&Json::List(s.list)).len() > 500);
        // The same order is never twice in one architecture.
        for shapes in orders::ALL {
            let mut all: Vec<&str> = shapes.iter().flat_map(|s| s.only.iter().copied()).collect();
            let many = all.len();
            all.sort_unstable();
            all.dedup();
            assert!(all.len() == many && (shapes.len() == 1 || shapes.iter().all(|s| !s.only.is_empty())), "{}", shapes[0].name);
        }
    }

    #[test]
    fn what_it_says_of_itself() {
        with(true, |say, get, _, events, _| {
            say("{'execute': 'qmp_capabilities'}{'execute': 'query-qmp-schema'}");
            get();
            let said = get();
            let all = json::parse(said.as_bytes()).unwrap();
            let list = whole(all.get("return").unwrap());
            for (name, wanted) in [("now", r#""allow-oob": true"#), ("add", r#""features": ["deprecated"]"#), ("make", r#""tag": "type""#), ("nest", r#""alternate""#), ("keys", r#""features": ["unstable"]"#)] {
                assert!(list.iter().any(|o| o.get("name").and_then(Json::text) == Some(name)) && said.contains(wanted), "{wanted}: {said}");
            }
            // Many at once of those that a guest causes: the first one, and later the last one.
            for n in 0..5u64 {
                events.tell("WATCHDOG", Some(object([("n", n.into())])));
            }
            assert!(get().contains(r#""data": {"n": 0}"#));
            let at = events.late().unwrap();
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            assert_eq!(events.late(), None);
            assert!(get().contains(r#""data": {"n": 4}"#));
        });
    }
}
