//! The questions: what each screen shows, and what each key does. It never decides: it asks `install.py`, by lines of JSON
//! (packaging/iso/talk.py has all of them), and shows its answers.
use crate::draw::*;
use crate::input::Key;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Begin {
    language: String,
    languages: Vec<(String, String)>,
    keyboard: String,
    keyboards: Vec<(String, String)>,
    steps: Vec<(String, String)>,
    zones: Zones,
    password_least: usize,
}

/// The time zones in sight, and the one that is chosen or proposed.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Zones {
    zone: String,
    proposed: bool,
    rows: Vec<Zone>,
    more: usize,
    /// Why there are no rows.
    nothing: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Zone {
    id: String,
    name: String,
    now: String,
    far: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Part {
    size: u64,
    size_text: String,
    what: String,
    label: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Drive {
    id: String,
    size: u64,
    size_text: String,
    name: String,
    serial: String,
    bus: String,
    refused: String,
    holds: Vec<String>,
    parts: Vec<Part>,
    asks_for: Option<String>,
}

/// What another drive would be as the second one of a mirror.
#[derive(Deserialize, Clone, Debug)]
pub struct With {
    id: String,
    /// Why it cannot be.
    why: String,
    /// It is as the first one, so a mirror is recommended.
    alike: bool,
    /// What of the larger one would not be used.
    unused: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Card {
    mac: String,
    name: String,
    port: String,
    cable: bool,
    now: String,
    #[serde(default)]
    proposed: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Plan {
    plan: String,
    name: String,
    keyboard: String,
    zone: String,
    network: String,
    card: Card,
    drives: Vec<Drive>,
    unused: String,
    others: Vec<Drive>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    Language,
    Drive,
    NotEmpty,
    Second,
    SecondNotEmpty,
    Network,
    Access,
    Review,
    Progress,
    Ready,
    Stopped,
}

/// What can have the keyboard: a list, a field or a button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stop {
    List(usize),
    Field(usize),
    Back,
    Next,
}

/// Where something can be clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Row(usize, usize),
    /// More rows of a list, from this one on.
    More(usize),
    Only(Stop),
}

const PROBE: usize = 0;
const WORDS: usize = 1;
const ADDRESS: usize = 2;
const GATEWAY: usize = 3;
const DNS: usize = 4;
const NAME: usize = 5;
const PASSWORD: usize = 6;
const AGAIN: usize = 7;
const PLACE: usize = 8;
const SECOND_WORDS: usize = 9;

const WIDE: f32 = 680.0;
const NORMAL: Style = Style(15.0, false, TEXT);
const SMALL: Style = Style(13.0, false, MUTED);
const LABEL: Style = Style(14.0, true, TEXT);

pub struct Ui {
    pub at: At,
    focus: Stop,
    begin: Begin,
    drives: Vec<Drive>,
    drive: Option<usize>,
    /// For the second one of a mirror. Empty if there is no other that can be chosen.
    with: Vec<With>,
    /// 0 is that there is none, and the next ones are those of `with`.
    second: Option<usize>,
    /// The first drive that is seen, if they do not all fit.
    first: usize,
    fit: usize,
    /// One came or went, and they have not been asked for since then.
    changed: bool,
    cards: Vec<Card>,
    card: usize,
    fixed: bool,
    fields: [String; 10],
    clear: bool,
    plan: Option<Plan>,
    step: String,
    done: Option<(u64, u64)>,
    end: (String, bool),
    why: String,
    /// What was asked and has no answer yet, in order.
    asked: VecDeque<&'static str>,
    /// What has to be sent.
    pub out: Vec<Value>,
    pub over: bool,
    spots: Vec<(Rect, Spot)>,
}

impl Ui {
    pub fn new() -> Self {
        let mut ui = Self {
            at: At::Language,
            focus: Stop::List(0),
            begin: Begin::default(),
            drives: vec![],
            drive: None,
            with: vec![],
            second: None,
            first: 0,
            fit: 1,
            changed: false,
            cards: vec![],
            card: 0,
            fixed: false,
            fields: Default::default(),
            clear: false,
            plan: None,
            step: String::new(),
            done: None,
            end: Default::default(),
            why: String::new(),
            asked: VecDeque::new(),
            out: vec![],
            over: false,
            spots: vec![],
        };
        ui.ask("begin", json!({}));
        ui
    }

    fn t(&self, en: &'static str, es: &'static str) -> &'static str {
        if self.begin.language == "es" { es } else { en }
    }

    fn ask(&mut self, what: &'static str, mut with: Value) {
        with["ask"] = json!(what);
        self.asked.push_back(what);
        self.out.push(with);
    }

    /// By itself only where they are seen: what was accepted is looked at again before writing anything.
    pub fn drives_changed(&mut self) {
        self.changed = true;
        self.look_again();
    }

    fn look_again(&mut self) {
        if self.changed && self.at == At::Drive && self.asked.is_empty() {
            self.changed = false;
            self.ask("drives", json!({}));
        }
    }

    /// The questions of the page, if they are there and not only the page without them.
    pub fn questions(&self) -> Option<At> {
        let asks = !matches!(self.at, At::Progress | At::Ready | At::Stopped) && !self.begin.languages.is_empty();
        asks.then_some(self.at)
    }

    /// Whoever installs has to know that somebody can see them: if not, it asks them in text.
    pub fn shown(&mut self, page: At) {
        self.ask("shown", json!({"page": format!("{page:?}")}));
    }

    // ---- What install.py says ----

    pub fn heard(&mut self, v: Value) -> Result<(), String> {
        let wrong = |e: serde_json::Error| e.to_string();
        match v["event"].as_str() {
            Some("step") => {
                self.at = At::Progress;
                self.step = v["step"].as_str().unwrap_or_default().into();
                self.done = v["done"].as_u64().zip(v["of"].as_u64());
                return Ok(());
            }
            Some("done") => {
                self.end = (v["address"].as_str().unwrap_or_default().into(), v["may_change"] == true);
                self.go(At::Ready);
                return Ok(());
            }
            Some("stopped") => {
                self.go(At::Stopped);
                self.why = v["why"].as_str().unwrap_or_default().into();
                return Ok(());
            }
            Some(_) => return Ok(()),
            None => {}
        }
        let what = self.asked.pop_front().ok_or("an answer that nobody asked for")?;
        if let Some(e) = v["error"].as_str() {
            self.why = e.into();
            return if what == "begin" { Err(e.into()) } else { Ok(()) };
        }
        let ok = v["ok"].clone();
        match what {
            "begin" | "language" => {
                // With the usual keyboard of the language, unless one was chosen: install.py knows.
                self.begin = serde_json::from_value(ok).map_err(wrong)?;
            }
            "keyboard" | "zones" | "zone" => self.begin.zones = serde_json::from_value(ok).map_err(wrong)?,
            "drives" => {
                let new: Vec<Drive> = serde_json::from_value(ok).map_err(wrong)?;
                // None is chosen for anybody. What a person chose stays when another one comes or goes, if it is the same in everything.
                let was = self.drive.take().and_then(|d| self.drives.get(d));
                self.drive = new.iter().position(|d| Some(d) == was);
                self.first = self.drive.map_or(0, |d| d.saturating_sub(self.fit.saturating_sub(1)));
                self.drives = new;
                self.fields[WORDS].clear();
            }
            "accept" if self.at == At::NotEmpty => self.ask_second(),
            "accept" => self.ask("cards", json!({})),
            "seconds" => {
                self.with = serde_json::from_value(ok).map_err(wrong)?;
                self.second = None;
                self.fields[SECOND_WORDS].clear();
                if self.with.is_empty() {
                    self.ask("cards", json!({}))
                } else {
                    self.go(At::Second)
                }
            }
            "cards" => {
                self.cards = serde_json::from_value(ok).map_err(wrong)?;
                self.card = 0;
                self.go(At::Network);
            }
            "network" => {
                if self.fields[NAME].is_empty() {
                    self.fields[NAME] = self.cards.get(self.card).map(|c| c.proposed.clone()).unwrap_or_default();
                }
                self.go(At::Access);
            }
            "plan" => {
                self.plan = Some(serde_json::from_value(ok).map_err(wrong)?);
                self.go(At::Review);
            }
            "install" => self.at = At::Progress,
            "leave" => self.over = true,
            _ => {}
        }
        self.look_again();
        Ok(())
    }

    // ---- What a person does ----

    fn go(&mut self, at: At) {
        self.at = at;
        self.why.clear();
        self.clear = false;
        self.focus = match at {
            At::Language | At::Drive | At::Second | At::Network => Stop::List(0),
            At::NotEmpty => Stop::Field(WORDS),
            At::SecondNotEmpty => Stop::Field(SECOND_WORDS),
            At::Access => Stop::Field(NAME),
            // The one that erases is never the one at hand.
            At::Review => Stop::Back,
            At::Progress | At::Ready | At::Stopped => Stop::Next,
        };
        self.look_again();
    }

    /// In the order of the Tab key.
    fn stops(&self) -> Vec<Stop> {
        use Stop::*;
        let mut s = match self.at {
            At::Language if self.begin.zones.rows.is_empty() => vec![List(0), List(1), Field(PLACE), Field(PROBE)],
            At::Language => vec![List(0), List(1), Field(PLACE), List(2), Field(PROBE)],
            At::Drive | At::Second => vec![List(0)],
            At::NotEmpty => vec![Field(WORDS)],
            At::SecondNotEmpty => vec![Field(SECOND_WORDS)],
            At::Network if self.fixed => vec![List(0), List(1), Field(ADDRESS), Field(GATEWAY), Field(DNS)],
            At::Network => vec![List(0), List(1)],
            At::Access => vec![Field(NAME), Field(PASSWORD), Field(AGAIN)],
            At::Review | At::Progress | At::Ready | At::Stopped => vec![],
        };
        if matches!(self.at, At::Drive | At::NotEmpty | At::Second | At::SecondNotEmpty | At::Network | At::Access | At::Review) {
            s.push(Back);
        }
        if self.may_go_on() {
            s.push(Next);
        }
        s
    }

    fn may_go_on(&self) -> bool {
        self.asked.is_empty()
            && match self.at {
                At::Language => !self.begin.zones.zone.is_empty(),
                At::Drive => self.drive.is_some(),
                At::NotEmpty => !self.fields[WORDS].trim().is_empty(),
                At::Second => self.second.is_some(),
                At::SecondNotEmpty => !self.fields[SECOND_WORDS].trim().is_empty(),
                At::Network => !self.cards.is_empty() && (!self.fixed || !self.fields[ADDRESS].is_empty()),
                At::Access => !self.fields[NAME].is_empty() && self.fields[PASSWORD].chars().count() >= self.begin.password_least && self.fields[PASSWORD] == self.fields[AGAIN],
                At::Review => self.plan.is_some(),
                At::Progress => false,
                At::Ready | At::Stopped => true,
            }
    }

    fn network(&self) -> Value {
        if self.fixed {
            let dns: Vec<_> = self.fields[DNS].split([' ', ',']).filter(|d| !d.is_empty()).collect();
            json!({"address": self.fields[ADDRESS].trim(), "gateway": self.fields[GATEWAY].trim(), "dns": dns})
        } else {
            json!({"address": "dhcp", "gateway": "", "dns": []})
        }
    }

    fn ask_second(&mut self) {
        let drive = &self.drives[self.drive.unwrap_or(0)].id;
        self.ask("seconds", json!({"drive": drive}))
    }

    /// The second one of the mirror, if there is to be one.
    fn other(&self) -> Option<&Drive> {
        let id = &self.with.get(self.second?.checked_sub(1)?)?.id;
        self.drives.iter().find(|d| d.id == *id)
    }

    fn next(&mut self) {
        if !self.may_go_on() {
            return;
        }
        self.why.clear();
        match self.at {
            At::Language => {
                self.changed = true;
                self.go(At::Drive);
            }
            At::Drive => match self.drive.and_then(|d| self.drives.get(d)) {
                Some(d) if d.asks_for.is_some() => {
                    self.fields[WORDS].clear();
                    self.go(At::NotEmpty)
                }
                _ => self.ask_second(),
            },
            At::Second => match self.other() {
                Some(d) if d.asks_for.is_some() => {
                    self.fields[SECOND_WORDS].clear();
                    self.go(At::SecondNotEmpty)
                }
                _ => self.ask("cards", json!({})),
            },
            At::SecondNotEmpty => {
                let Some(id) = self.other().map(|d| d.id.clone()) else { return };
                self.ask("accept", json!({"drive": id, "words": self.fields[SECOND_WORDS]}))
            }
            At::NotEmpty => {
                let drive = &self.drives[self.drive.unwrap_or(0)].id;
                self.ask("accept", json!({"drive": drive, "words": self.fields[WORDS]}))
            }
            At::Network => self.ask("network", self.network()),
            At::Access => {
                let (Some(d), Some(c)) = (self.drive.and_then(|d| self.drives.get(d)), self.cards.get(self.card)) else { return };
                let mut plan = self.network();
                plan["name"] = json!(self.fields[NAME].trim());
                let (mut drives, mut words) = (vec![&d.id], vec![&self.fields[WORDS]]);
                if let Some(o) = self.other() {
                    drives.push(&o.id);
                    words.push(&self.fields[SECOND_WORDS]);
                }
                (plan["drives"], plan["words"]) = (json!(drives), json!(words));
                plan["mac"] = json!(c.mac);
                plan["password"] = json!(self.fields[PASSWORD]);
                plan["again"] = json!(self.fields[AGAIN]);
                self.ask("plan", plan)
            }
            At::Review => {
                if let Some(p) = &self.plan {
                    let plan = json!({"plan": p.plan});
                    self.ask("install", plan)
                }
            }
            At::Progress => {}
            At::Ready => self.ask("leave", json!({"how": "reboot"})),
            At::Stopped => self.over = true,
        }
    }

    fn back(&mut self) {
        if !self.asked.is_empty() {
            return;
        }
        let to = match self.at {
            At::Drive => At::Language,
            At::NotEmpty | At::Second => At::Drive,
            At::SecondNotEmpty => At::Second,
            At::Network if self.with.is_empty() => At::Drive,
            At::Network => At::Second,
            At::Access => At::Network,
            At::Review => At::Access,
            _ => return,
        };
        self.go(to);
    }

    /// The rows of a list that can be chosen, and the one that is.
    fn rows(&self, list: usize) -> (Vec<usize>, Option<usize>) {
        let of = |all: &[(String, String)], now: &str| ((0..all.len()).collect(), all.iter().position(|x| x.0 == now));
        match (self.at, list) {
            (At::Language, 0) => of(&self.begin.languages, &self.begin.language),
            (At::Language, 1) => of(&self.begin.keyboards, &self.begin.keyboard),
            (At::Language, _) => ((0..self.begin.zones.rows.len()).collect(), self.begin.zones.rows.iter().position(|z| z.id == self.begin.zones.zone)),
            (At::Drive, _) => ((0..self.drives.len()).filter(|d| self.drives[*d].refused.is_empty()).collect(), self.drive),
            (At::Second, _) => ((0..=self.with.len()).filter(|n| *n == 0 || self.with[*n - 1].why.is_empty()).collect(), self.second),
            (At::Network, 0) => ((0..self.cards.len()).collect(), Some(self.card)),
            (At::Network, _) => (vec![0, 1], Some(self.fixed as usize)),
            _ => (vec![], None),
        }
    }

    fn choose(&mut self, list: usize, row: usize) {
        if !self.asked.is_empty() || !self.rows(list).0.contains(&row) || self.rows(list).1 == Some(row) {
            return;
        }
        self.why.clear();
        match (self.at, list) {
            (At::Language, 0) => {
                let id = self.begin.languages[row].0.clone();
                self.ask("language", json!({"language": id}));
            }
            (At::Language, 1) => {
                self.begin.keyboard = self.begin.keyboards[row].0.clone();
                self.ask("keyboard", json!({"keyboard": self.begin.keyboard}));
            }
            (At::Language, _) => {
                let id = self.begin.zones.rows[row].id.clone();
                self.ask("zone", json!({"zone": id}));
            }
            (At::Drive, _) => {
                self.drive = Some(row);
                if row < self.first {
                    self.first = row;
                } else if row >= self.first + self.fit {
                    self.first = row + 1 - self.fit;
                }
            }
            (At::Second, _) => {
                self.second = Some(row);
                self.fields[SECOND_WORDS].clear();
            }
            (At::Network, 0) => self.card = row,
            (At::Network, _) => self.fixed = row == 1,
            _ => {}
        }
    }

    pub fn key(&mut self, k: Key) {
        let place = self.fields[PLACE].clone();
        let stops = self.stops();
        let here = stops.iter().position(|s| *s == self.focus);
        let step = |by: usize| match here {
            Some(n) if !stops.is_empty() => Some(stops[(n + by) % stops.len()]),
            _ => stops.first().copied(),
        };
        match (k, self.focus) {
            (Key::Tab, _) => self.focus = step(1).unwrap_or(self.focus),
            (Key::BackTab, _) => self.focus = step(stops.len().max(1) - 1).unwrap_or(self.focus),
            (Key::Escape, _) => self.back(),
            (Key::F5, _) if self.at == At::Drive && self.asked.is_empty() => {
                self.drive = None;
                self.ask("drives", json!({}))
            }
            (Key::F2, _) if self.at == At::Access => self.clear = !self.clear,
            (Key::Up | Key::Down, Stop::List(l)) => {
                let (rows, now) = self.rows(l);
                let to = match (now, k) {
                    (None, Key::Down) => rows.first(),
                    (None, _) => rows.last(),
                    (Some(n), Key::Down) => rows.iter().find(|r| **r > n),
                    (Some(n), _) => rows.iter().rev().find(|r| **r < n),
                };
                if let Some(&to) = to {
                    self.choose(l, to);
                }
            }
            (Key::Left | Key::Right, Stop::Back | Stop::Next) => {
                let to = if k == Key::Left { Stop::Back } else { Stop::Next };
                if stops.contains(&to) {
                    self.focus = to;
                }
            }
            (Key::Enter, Stop::Back) => self.back(),
            (Key::Enter, Stop::Next) => self.next(),
            (Key::Enter, Stop::Field(PLACE)) if self.asked.is_empty() && self.begin.zones.rows.len() == 1 => {
                self.choose(2, 0);
                self.focus = Stop::List(2);
            }
            (Key::Enter, _) if self.may_go_on() && self.at != At::Language => self.next(),
            // To what is missing, and never to the button that goes back.
            (Key::Enter, _) => self.focus = step(1).filter(|s| *s != Stop::Back).unwrap_or(self.focus),
            (Key::Char(' '), Stop::Back) => self.back(),
            (Key::Char(' '), Stop::Next) => self.next(),
            (Key::Char(c), Stop::Field(f)) if !c.is_control() && self.fields[f].chars().count() < 256 => {
                self.why.clear();
                self.fields[f].push(c)
            }
            (Key::Erase, Stop::Field(f)) => drop(self.fields[f].pop()),
            (Key::EraseAll, Stop::Field(f)) => self.fields[f].clear(),
            _ => {}
        }
        if self.fields[PLACE] != place {
            self.ask("zones", json!({"text": self.fields[PLACE]}));
        }
    }

    /// In units of drawing.
    pub fn click(&mut self, x: f32, y: f32) {
        let Some((_, spot)) = self.spots.iter().rev().find(|(r, _)| r.has(x, y)).copied() else { return };
        match spot {
            Spot::Row(l, r) => {
                self.focus = Stop::List(l);
                self.choose(l, r);
            }
            Spot::More(from) => self.first = from,
            Spot::Only(s) if !self.stops().contains(&s) => {}
            Spot::Only(Stop::Back) => self.back(),
            Spot::Only(Stop::Next) => self.next(),
            Spot::Only(s) => self.focus = s,
        }
    }

    // ---- What is seen ----

    pub fn draw(&mut self, c: &mut Canvas) {
        c.clear();
        self.spots.clear();
        let (w, h) = c.size();
        c.fill(rect(0.0, 0.0, w, 52.0), 0.0, CHROME);
        c.fill(rect(0.0, 51.0, w, 1.0), 0.0, LINE);
        c.text(28.0, 26.0, "Oxhive", Style(16.0, true, TEXT));
        let steps = [
            (At::Language, self.t("Language", "Idioma")),
            (At::Drive, self.t("Drive", "Disco")),
            (At::Network, self.t("Network", "Red")),
            (At::Access, self.t("Access", "Acceso")),
            (At::Review, self.t("Review", "Revisión")),
        ];
        let at = if matches!(self.at, At::NotEmpty | At::Second | At::SecondNotEmpty) { At::Drive } else { self.at };
        if let Some(now) = steps.iter().position(|s| s.0 == at) {
            let mut x = w - 28.0;
            for (n, (_, name)) in steps.iter().enumerate().rev() {
                let style = Style(13.0, n == now, if n <= now { TEXT } else { MUTED });
                x -= c.wide(name, style);
                c.text(x, 26.0, name, style);
                x -= 22.0;
            }
        }
        let x = ((w - WIDE) / 2.0).floor();
        let y = 96.0;
        match self.at {
            At::Language => self.draw_language(c, x, y),
            At::Drive => self.draw_drive(c, x, y, h - 68.0),
            At::NotEmpty => self.draw_not_empty(c, x, y, self.drive.and_then(|d| self.drives.get(d)).cloned(), WORDS),
            At::Second => self.draw_second(c, x, y, h - 68.0),
            At::SecondNotEmpty => self.draw_not_empty(c, x, y, self.other().cloned(), SECOND_WORDS),
            At::Network => self.draw_network(c, x, y),
            At::Access => self.draw_access(c, x, y),
            At::Review => self.draw_review(c, x, y),
            At::Progress => self.draw_progress(c, x, y),
            At::Ready => self.draw_ready(c, x, y),
            At::Stopped => self.draw_stopped(c, x, y),
        }
        self.draw_foot(c, w, h);
    }

    fn title(&self, c: &mut Canvas, x: f32, y: f32, title: &str, more: &str) -> f32 {
        c.text(x, y + 18.0, title, Style(28.0, true, TEXT));
        c.paragraph(x, y + 53.0, WIDE, more, Style(15.0, false, MUTED)) + 16.0
    }

    fn draw_foot(&mut self, c: &mut Canvas, w: f32, h: f32) {
        c.fill(rect(0.0, h - 68.0, w, 1.0), 0.0, LINE);
        let y = h - 52.0;
        let (back, next) = match self.at {
            At::Language | At::Network | At::Access => (self.t("Back", "Atrás"), self.t("Continue", "Continuar")),
            At::Drive | At::Second => (self.t("Back", "Atrás"), self.t("Continue", "Continuar")),
            At::NotEmpty | At::SecondNotEmpty => (self.t("Choose another drive", "Elegir otro disco"), self.t("Use this drive", "Usar este disco")),
            At::Review => (self.t("Back", "Atrás"), self.t("Erase and install", "Borrar e instalar")),
            At::Progress => ("", ""),
            At::Ready => ("", self.t("Restart", "Reiniciar")),
            At::Stopped => ("", self.t("Close", "Cerrar")),
        };
        let mut x = w - 28.0;
        for (stop, name) in [(Stop::Next, next), (Stop::Back, back)] {
            if name.is_empty() || (stop == Stop::Back && self.at == At::Language) {
                continue;
            }
            let on = stop == Stop::Back || self.may_go_on();
            let danger = stop == Stop::Next && matches!(self.at, At::NotEmpty | At::SecondNotEmpty | At::Review);
            let style = Style(15.0, false, if stop == Stop::Next { if on { BACK } else { MUTED } } else { TEXT });
            let r = rect(x - c.wide(name, style) - 36.0, y, c.wide(name, style) + 36.0, 36.0);
            if stop == Stop::Next {
                c.fill(r, 7.0, if !on { FILL } else if danger { BAD } else { ACCENT });
            } else {
                c.border(r, 7.0, 1.0, EDGE);
            }
            c.text(r.x + 18.0, y + 18.0, name, style);
            if self.focus == stop && on {
                c.border(r.grow(4.0), 10.0, 2.0, ACCENT);
            }
            self.spots.push((r, Spot::Only(stop)));
            x = r.x - 12.0;
        }
        let refused = self.drives.iter().filter(|d| !d.refused.is_empty()).count();
        let hint: String = match self.at {
            _ if !self.asked.is_empty() => self.t("One moment…", "Un momento…").into(),
            At::Language if self.begin.zones.zone.is_empty() => self.t("Choose a time zone to go on. UTC is one of them.", "Elige una zona horaria para seguir. UTC es una de ellas.").into(),
            At::Language => self.t("Arrows to choose, Tab to move, Enter to go on", "Flechas para elegir, Tab para moverse, Intro para seguir").into(),
            At::Drive if self.drive.is_none() && refused < self.drives.len() => self.t("Choose a drive to go on. Look again: F5", "Elige un disco para seguir. Volver a mirar: F5").into(),
            At::Drive => self.t("Look again: F5", "Volver a mirar: F5").into(),
            At::Second if self.second.is_none() => self.t("Choose to go on: a second drive, or only one", "Elige para seguir: un segundo disco, o solo uno").into(),
            At::Access => self.t("F2 shows what you write", "F2 muestra lo que escribes").into(),
            _ => String::new(),
        };
        // A long reason goes above the line, where there is room.
        if self.why.is_empty() || self.at == At::Stopped {
            c.text(28.0, h - 34.0, &hint, SMALL);
        } else {
            let style = Style(14.0, false, BAD);
            let lines = c.lines(&self.why, style, x - 48.0);
            let mut y = h - 34.0 - (lines.len() as f32 - 1.0) * 9.0;
            for l in lines.iter().take(3) {
                c.text(28.0, y, l, style);
                y += 18.0;
            }
        }
    }

    fn frame(&self, c: &mut Canvas, r: Rect, stop: Stop) {
        c.border(r, 10.0, 1.0, LINE);
        if self.focus == stop {
            c.border(r.grow(3.0), 13.0, 2.0, ACCENT);
        }
    }

    fn dot(&self, c: &mut Canvas, x: f32, y: f32, on: bool) {
        let r = rect(x, y - 9.0, 18.0, 18.0);
        if on {
            c.fill(r, 9.0, ACCENT);
            c.fill(r.grow(-5.5), 9.0, BACK);
        } else {
            c.border(r, 9.0, 1.5, EDGE);
        }
    }

    /// A list of names, all of them in sight.
    fn choices(&mut self, c: &mut Canvas, r: Rect, list: usize, names: &[String]) -> f32 {
        let high = 36.0;
        let r = rect(r.x, r.y, r.w, high * names.len() as f32);
        let now = self.rows(list).1;
        for (n, name) in names.iter().enumerate() {
            let row = rect(r.x, r.y + high * n as f32, r.w, high);
            if now == Some(n) {
                let ends = (n == 0 || n + 1 == names.len()) as u8 as f32;
                c.fill(row, 9.0 * ends, TINT);
            }
            if n > 0 {
                c.fill(rect(r.x, row.y, r.w, 1.0), 0.0, LINE);
            }
            self.dot(c, r.x + 16.0, row.y + high / 2.0, now == Some(n));
            c.text(r.x + 46.0, row.y + high / 2.0, name, NORMAL);
            self.spots.push((row, Spot::Row(list, n)));
        }
        self.frame(c, r, Stop::List(list));
        r.bottom()
    }

    fn field(&mut self, c: &mut Canvas, r: Rect, label: &str, field: usize) -> f32 {
        c.text(r.x, r.y + 8.0, label, LABEL);
        let b = rect(r.x, r.y + 22.0, r.w, 38.0);
        let on = self.focus == Stop::Field(field);
        c.border(b, 7.0, 1.0, EDGE);
        if on {
            c.border(b.grow(1.0), 8.0, 2.0, ACCENT);
        }
        let hidden = matches!(field, PASSWORD | AGAIN) && !self.clear;
        let mut text: Vec<char> = if hidden { self.fields[field].chars().map(|_| '•').collect() } else { self.fields[field].chars().collect() };
        // The end is what is being written.
        while c.wide(&text.iter().collect::<String>(), NORMAL) > b.w - 30.0 {
            text.remove(0);
        }
        let end = c.text(b.x + 13.0, b.y + 19.0, &text.iter().collect::<String>(), NORMAL);
        if on {
            c.fill(rect(end + 1.0, b.y + 10.0, 1.5, 18.0), 0.0, TEXT);
        }
        self.spots.push((b, Spot::Only(Stop::Field(field))));
        b.bottom() + 16.0
    }

    fn draw_language(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let y = self.title(c, x, y, self.t("Language, keyboard and time zone", "Idioma, teclado y zona horaria"), self.t("The keyboard is also that of the console of this server. The automatic backups begin at their hour in this time zone.", "El teclado es también el de la consola de este servidor. Las copias automáticas empiezan a su hora en esta zona horaria."));
        let half = (WIDE - 18.0) / 2.0;
        let names = |all: &[(String, String)]| all.iter().map(|n| n.1.clone()).collect::<Vec<_>>();
        let (languages, keyboards) = (names(&self.begin.languages), names(&self.begin.keyboards));
        c.text(x, y, self.t("Language", "Idioma"), LABEL);
        c.text(x + half + 18.0, y, self.t("Keyboard", "Teclado"), LABEL);
        let under = self.choices(c, rect(x, y + 14.0, half, 0.0), 0, &languages) + 22.0;
        let end = self.choices(c, rect(x + half + 18.0, y + 14.0, half, 0.0), 1, &keyboards);
        let below = self.draw_zones(c, rect(x, under, half, 0.0));
        let label = self.t("Try the keyboard here before you write a password", "Prueba aquí el teclado antes de escribir una contraseña");
        self.field(c, rect(x, (end + 20.0).max(below), WIDE, 0.0), label, PROBE);
    }

    fn draw_zones(&mut self, c: &mut Canvas, r: Rect) -> f32 {
        let y = self.field(c, r, self.t("Time zone", "Zona horaria"), PLACE) - 8.0;
        if self.fields[PLACE].is_empty() {
            c.text(r.x + 15.0, r.y + 41.0, self.t("Write a city or a country", "Escribe una ciudad o un país"), Style(15.0, false, FAINT));
        }
        let z = self.begin.zones.clone();
        if z.rows.is_empty() {
            return c.paragraph(r.x, y + 12.0, r.w, &z.nothing, Style(14.0, false, BAD)) + 8.0;
        }
        // With the sign of less, that is wider than a hyphen.
        let hours: Vec<_> = z.rows.iter().map(|z| if z.far == z.id { z.now.clone() } else { format!("{} {}", z.now, z.far.replace('-', "\u{2212}")) }).collect();
        let names: Vec<_> = z.rows.iter().zip(&hours).map(|(z, h)| c.short(&z.name, NORMAL, r.w - 74.0 - c.wide(h, SMALL))).collect();
        let end = self.choices(c, rect(r.x, y, r.w, 0.0), 2, &names);
        for (n, h) in hours.iter().enumerate() {
            c.text(r.x + r.w - 14.0 - c.wide(h, SMALL), y + 18.0 + 36.0 * n as f32, h, SMALL);
        }
        let note = if z.proposed {
            self.t("Proposed because of the keyboard. Write another place to change it.", "Propuesta por el teclado. Escribe otro lugar para cambiarla.").into()
        } else if z.more > 0 {
            format!("{} {}", z.more, self.t("more: write more of the name.", "más: escribe más del nombre."))
        } else {
            self.t("This is the hour there now, if the clock of this computer is right.", "Es la hora que es allí ahora, si el reloj de este equipo va bien.").into()
        };
        c.paragraph(r.x, end + 16.0, r.w, &note, SMALL) + 6.0
    }

    fn icon(&self, c: &mut Canvas, d: &Drive, x: f32, y: f32, color: Color) {
        // In a square of 16, drawn at 30.
        let k = 30.0 / 16.0;
        let at = |px: f32, py: f32| (x + px * k, y - 15.0 + py * k);
        let boxed = |c: &mut Canvas, px: f32, py: f32, w: f32, h: f32, round: f32| {
            let (bx, by) = at(px, py);
            c.border(rect(bx, by, w * k, h * k), round * k, 1.8, color)
        };
        match d.bus.as_str() {
            "nvme" => {
                boxed(c, 1.5, 5.0, 13.0, 6.0, 1.0);
                boxed(c, 4.0, 7.0, 2.0, 2.0, 0.0);
                boxed(c, 8.0, 7.0, 2.0, 2.0, 0.0);
                c.line(at(12.3, 5.2), at(12.3, 10.8), 1.8, color);
            }
            "usb" => {
                boxed(c, 4.5, 6.5, 7.0, 7.2, 1.0);
                boxed(c, 5.7, 2.3, 4.6, 4.7, 0.0);
            }
            _ => {
                boxed(c, 2.5, 2.0, 11.0, 3.8, 1.9);
                for px in [3.0, 13.0] {
                    c.line(at(px, 4.0), at(px, 12.0), 1.8, color);
                }
                for py in [8.0, 12.0] {
                    let bend = [(3.0, py), (4.4, py + 1.3), (8.0, py + 1.8), (11.6, py + 1.3), (13.0, py)];
                    for p in bend.windows(2) {
                        c.line(at(p[0].0, p[0].1), at(p[1].0, p[1].1), 1.8, color);
                    }
                }
            }
        }
    }

    fn contents(&self, d: &Drive) -> String {
        let mut all: Vec<_> = d.parts.iter().map(|p| if p.label.is_empty() { format!("{}, {}", p.what, p.size_text) } else { format!("“{}”, {}", p.label, p.size_text) }).collect();
        if all.is_empty() {
            all = d.holds.clone();
        } else if d.parts.iter().map(|p| p.size).sum::<u64>() < d.size / 20 * 19 {
            all.push(self.t("the rest free", "el resto libre").into());
        }
        capital(&all.join(" · "))
    }

    fn high(d: &Drive) -> f32 {
        if !d.parts.is_empty() && d.refused.is_empty() { 104.0 } else if d.holds.is_empty() || !d.refused.is_empty() { 68.0 } else { 86.0 }
    }

    fn one_drive(&self, c: &mut Canvas, r: Rect, d: &Drive, dot: Option<bool>, good: bool) {
        let good = good && d.refused.is_empty();
        let (color, mut x) = (if good { TEXT } else { MUTED }, r.x + 18.0);
        let y = r.y + r.h / 2.0;
        if let Some(on) = dot {
            if good {
                self.dot(c, x, y, on);
            }
            x += 34.0;
        }
        self.icon(c, d, x, y, if good { TEXT } else { FAINT });
        x += 46.0;
        let size = Style(17.0, good, color);
        let right = r.x + r.w - 18.0 - c.wide(&d.size_text, size);
        c.text(right, y, &d.size_text, size);
        let most = right - x - 20.0;
        c.text(x, r.y + 25.0, &c.short(&d.name, NORMAL, most), Style(15.0, false, color));
        let line = r.y + 46.0;
        if !good {
            // Why it cannot be the second one goes below.
            let text = if d.refused.is_empty() { format!("{} {}", self.t("Serial number", "Número de serie"), d.serial) } else { capital(&d.refused) };
            c.text(x, line, &c.short(&text, SMALL, most), SMALL);
            return;
        }
        let serial = if d.serial.is_empty() { self.t("No serial number", "Sin número de serie").to_string() } else { format!("{} {}", self.t("Serial number", "Número de serie"), d.serial) };
        let (state, how) = if d.holds.is_empty() { (self.t("empty", "vacío"), MUTED) } else { (self.t("not empty", "con datos"), WARN) };
        let end = c.text(x, line, &format!("{} · ", c.short(&serial, SMALL, most - 90.0)), SMALL);
        c.text(end, line, state, Style(13.0, false, how));
        if d.holds.is_empty() {
            return;
        }
        let mut below = r.y + 66.0;
        if !d.parts.is_empty() {
            let bar = rect(x, r.y + 60.0, most, 9.0);
            c.fill(bar, 3.0, FILL);
            let mut from = bar.x;
            for (n, p) in d.parts.iter().enumerate() {
                let wide = ((p.size as f64 / d.size.max(1) as f64) as f32 * bar.w).max(3.0).min(bar.x + bar.w - from);
                if wide > 1.0 {
                    c.fill(rect(from, bar.y, (wide - 2.0).max(1.0), bar.h), 2.0, if n % 2 == 0 { WARN } else { MUTED });
                }
                from += wide;
            }
            below = r.y + 85.0;
        }
        c.text(x, below, &c.short(&self.contents(d), SMALL, most), SMALL);
    }

    fn draw_drive(&mut self, c: &mut Canvas, x: f32, y: f32, floor: f32) {
        let y = self.title(c, x, y, self.t("Where to install", "Dónde se instala"), self.t("Everything on the drive that you choose will be erased. The others are not touched.", "Todo lo que hay en el disco que elijas se borrará. Los demás no se tocan."));
        if self.drives.is_empty() {
            if self.asked.is_empty() {
                c.text(x, y + 10.0, self.t("There is no drive. Connect one and look again with F5.", "No hay ningún disco. Conecta uno y vuelve a mirar con F5."), NORMAL);
            }
            return;
        }
        let more = 32.0;
        let room = floor - 20.0 - y;
        let all: f32 = self.drives.iter().map(Self::high).sum();
        let scroll = all > room;
        let (mut top, start) = (y + if scroll { more } else { 0.0 }, y);
        let end = if scroll { floor - 20.0 - more } else { floor };
        self.first = if scroll { self.first.min(self.drives.len() - 1) } else { 0 };
        let mut n = self.first;
        self.fit = 0;
        while let Some(d) = self.drives.get(n) {
            let row = rect(x, top, WIDE, Self::high(d));
            if row.bottom() > end + 0.5 {
                break;
            }
            let on = self.drive == Some(n);
            if on {
                c.fill(row, 9.0 * (n == 0 || n + 1 == self.drives.len()) as u8 as f32, TINT);
            }
            if top > start {
                c.fill(rect(x, top, WIDE, 1.0), 0.0, LINE);
            }
            self.one_drive(c, row, d, Some(on), true);
            if d.refused.is_empty() {
                self.spots.push((row, Spot::Row(0, n)));
            }
            top = row.bottom();
            n += 1;
            self.fit += 1;
        }
        self.fit = self.fit.max(1);
        if scroll {
            let (above, below) = (self.first, self.drives.len() - n);
            let style = Style(13.0, true, if above > 0 { ACCENT } else { FAINT });
            c.text(x + 18.0, y + more / 2.0, &format!("↑ {above} {}", self.t("more above", "más arriba")), style);
            self.spots.push((rect(x, y, WIDE, more), Spot::More(self.first.saturating_sub(self.fit))));
            c.fill(rect(x, top, WIDE, 1.0), 0.0, LINE);
            let style = Style(13.0, true, if below > 0 { ACCENT } else { FAINT });
            c.text(x + 18.0, top + more / 2.0, &format!("↓ {below} {}", self.t("more below", "más abajo")), style);
            if below > 0 {
                self.spots.push((rect(x, top, WIDE, more), Spot::More(n)));
            }
            top += more;
        }
        self.frame(c, rect(x, y, WIDE, top - y), Stop::List(0));
    }

    /// With one drive nothing changes. With two, the node goes on when one fails.
    fn draw_second(&mut self, c: &mut Canvas, x: f32, y: f32, floor: f32) {
        let y = self.title(c, x, y, self.t("A second drive, as a mirror", "Un segundo disco, como espejo"), self.t("Both have the same at every moment: if one fails, the server goes on with the other, and also starts with it. The second one is erased too.", "Los dos tienen lo mismo en todo momento: si falla uno, el servidor sigue con el otro, y también arranca con él. El segundo también se borra."));
        let note = |w: &With| !w.why.is_empty() || w.alike || !w.unused.is_empty();
        let drive_high = |w: &With, d: &Drive| if w.why.is_empty() { Self::high(d) } else { 68.0 };
        let highs: Vec<f32> = std::iter::once(56.0).chain(self.with.iter().map(|w| self.drives.iter().find(|d| d.id == w.id).map_or(0.0, |d| drive_high(w, d) + if note(w) { 20.0 } else { 0.0 }))).collect();
        // The chosen one is always seen, with those before it that fit.
        let room = floor - 44.0 - y;
        let seen = |from: usize| highs[from..].iter().scan(0.0, |sum, h| { *sum += h; (*sum <= room).then_some(()) }).count().max(1);
        let mut from = 0;
        while from + seen(from) <= self.second.unwrap_or(0) {
            from += 1;
        }
        let (mut top, last) = (y, from + seen(from));
        for (n, high) in highs.iter().enumerate().take(last).skip(from) {
            let row = rect(x, top, WIDE, *high);
            let on = self.second == Some(n);
            if on {
                c.fill(row, 9.0 * (n == from || n + 1 == last) as u8 as f32, TINT);
            }
            if n > from {
                c.fill(rect(x, top, WIDE, 1.0), 0.0, LINE);
            }
            if n == 0 {
                self.dot(c, x + 18.0, top + 28.0, on);
                c.text(x + 52.0, top + 19.0, self.t("Only one drive", "Solo un disco"), NORMAL);
                c.text(x + 52.0, top + 38.0, self.t("If it fails, what is on it is lost. Another one can be added later, from the page", "Si falla, se pierde lo que tiene. Se puede añadir otro más adelante, desde la página"), SMALL);
                self.spots.push((row, Spot::Row(0, 0)));
            } else if let Some((w, d)) = self.with.get(n - 1).and_then(|w| Some((w.clone(), self.drives.iter().find(|d| d.id == w.id)?.clone()))) {
                let good = w.why.is_empty();
                self.one_drive(c, rect(x, top, WIDE, drive_high(&w, &d)), &d, Some(on), good);
                let (text, color) = if !good {
                    (capital(&w.why), MUTED)
                } else if w.alike {
                    (self.t("Recommended: it is like the first one", "Recomendado: es como el primero").to_string(), OK)
                } else {
                    (format!("{} {}", w.unused, self.t("of the larger one would not be used", "del más grande no se usarían")), WARN)
                };
                if note(&w) {
                    let style = Style(13.0, false, color);
                    c.text(x + 98.0, top + high - 16.0, &c.short(&text, style, WIDE - 120.0), style);
                }
                if good {
                    self.spots.push((row, Spot::Row(0, n)));
                }
            }
            top = row.bottom();
        }
        self.frame(c, rect(x, y, WIDE, top - y), Stop::List(0));
        if from > 0 || last < highs.len() {
            c.text(x, top + 16.0, &format!("{} {}", self.with.len(), self.t("drives: the arrows show the others", "discos: las flechas muestran los demás")), SMALL);
        }
    }

    fn draw_not_empty(&mut self, c: &mut Canvas, x: f32, y: f32, drive: Option<Drive>, words: usize) {
        let doubt = drive.as_ref().is_some_and(|d| d.asks_for.as_deref() == Some("whole"));
        let title = if doubt { self.t("Is it this drive?", "¿Es este disco?") } else { self.t("This drive is not empty", "Este disco no está vacío") };
        let mut y = self.title(c, x, y, title, self.t("If you go on, all of this is lost, and it cannot be recovered.", "Si sigues, todo esto se pierde y no se puede recuperar."));
        let Some(d) = drive else { return };
        let top = y;
        self.one_drive(c, rect(x, y, WIDE, Self::high(&d)), &d, None, true);
        y += Self::high(&d);
        for h in d.holds.iter().take(5) {
            c.fill(rect(x, y, WIDE, 1.0), 0.0, LINE);
            c.text(x + 18.0, y + 19.0, &c.short(&capital(h), NORMAL, WIDE - 36.0), NORMAL);
            y += 38.0;
        }
        if d.holds.len() > 5 {
            c.fill(rect(x, y, WIDE, 1.0), 0.0, LINE);
            c.text(x + 18.0, y + 19.0, &format!("{} {}", d.holds.len() - 5, self.t("things more", "cosas más")), SMALL);
            y += 38.0;
        }
        c.border(rect(x, top, WIDE, y - top), 10.0, 1.0, LINE);
        let label = if doubt { self.t("Write all of its serial number", "Escribe su número de serie completo") } else if d.serial.is_empty() { self.t("Write its size, as above", "Escribe su tamaño, como aparece arriba") } else { self.t("Write the last four characters of its serial number", "Escribe los cuatro últimos caracteres de su número de serie") };
        self.field(c, rect(x, y + 24.0, 220.0, 0.0), label, words);
    }

    fn draw_network(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let mut y = self.title(c, x, y, self.t("Network", "Red"), self.t("How the other computers will reach this server.", "Cómo llegarán a este servidor los demás equipos."));
        c.text(x, y, self.t("Card", "Tarjeta"), LABEL);
        y += 14.0;
        let top = y;
        // The chosen one is always seen.
        let from = (self.card + 1).saturating_sub(4);
        for n in from..self.cards.len().min(from + 4) {
            let (card, row) = (self.cards[n].clone(), rect(x, y, WIDE, 54.0));
            if n == self.card {
                c.fill(row, 9.0, TINT);
            }
            if y > top {
                c.fill(rect(x, y, WIDE, 1.0), 0.0, LINE);
            }
            self.dot(c, x + 16.0, y + 27.0, n == self.card);
            c.text(x + 46.0, y + 18.0, &c.short(&card.name, NORMAL, 440.0), NORMAL);
            c.text(x + 46.0, y + 37.0, &format!("{}, {}", card.port, card.mac), SMALL);
            let (state, color) = if card.cable { (self.t("With a cable", "Con cable"), OK) } else { (self.t("No cable", "Sin cable"), MUTED) };
            let style = Style(14.0, false, color);
            c.text(x + WIDE - 18.0 - c.wide(state, style), y + 27.0, state, style);
            self.spots.push((row, Spot::Row(0, n)));
            y += 54.0;
        }
        self.frame(c, rect(x, top, WIDE, y - top), Stop::List(0));
        if self.cards.len() > 4 {
            c.text(x, y + 14.0, &format!("{} {}", self.cards.len(), self.t("cards: the arrows show the others", "tarjetas: las flechas muestran las demás")), SMALL);
            y += 20.0;
        }
        y += 28.0;
        c.text(x, y, self.t("Address", "Dirección"), LABEL);
        y += 14.0;
        let top = y;
        let now = self.cards.get(self.card).map(|c| c.now.clone()).unwrap_or_default();
        let now = if now.is_empty() { self.t("It gives none now", "Ahora no da ninguna").to_string() } else { format!("{} {now}", self.t("Now:", "Ahora:")) };
        let texts = [
            (self.t("Automatic", "Automática"), format!("{} {now}", self.t("The network gives it (DHCP), and may change it.", "La da la red (DHCP), y puede cambiarla."))),
            (self.t("Fixed", "Fija"), self.t("Better for a server: it does not change", "Mejor para un servidor: no cambia").to_string()),
        ];
        for (n, (name, more)) in texts.iter().enumerate() {
            let row = rect(x, y, WIDE, 54.0);
            let on = self.fixed == (n == 1);
            if on {
                c.fill(row, 9.0, TINT);
            }
            if n > 0 {
                c.fill(rect(x, y, WIDE, 1.0), 0.0, LINE);
            }
            self.dot(c, x + 16.0, y + 27.0, on);
            c.text(x + 46.0, y + 18.0, name, NORMAL);
            c.text(x + 46.0, y + 37.0, more, SMALL);
            self.spots.push((row, Spot::Row(1, n)));
            y += 54.0;
        }
        self.frame(c, rect(x, top, WIDE, y - top), Stop::List(1));
        if self.fixed {
            y += 20.0;
            let names = [self.t("Address and prefix", "Dirección y prefijo"), self.t("Gateway", "Puerta de enlace"), "DNS"];
            let hints = ["192.0.2.10/24", "192.0.2.1", "192.0.2.53"];
            let wide = (WIDE - 36.0) / 3.0;
            for (n, name) in names.iter().enumerate() {
                let r = rect(x + n as f32 * (wide + 18.0), y, wide, 0.0);
                self.field(c, r, name, ADDRESS + n);
                if self.fields[ADDRESS + n].is_empty() && self.focus != Stop::Field(ADDRESS + n) {
                    c.text(r.x + 13.0, y + 41.0, hints[n], Style(15.0, false, FAINT));
                }
            }
        }
    }

    fn draw_access(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let mut y = self.title(c, x, y, self.t("Name and password", "Nombre y contraseña"), self.t("The password is of admin on the page, and of root on the console of this server.", "La contraseña es la de admin en la página, y la de root en la consola de este servidor."));
        for (f, name) in [(NAME, self.t("Name of this server", "Nombre de este servidor")), (PASSWORD, self.t("Password", "Contraseña")), (AGAIN, self.t("The same again", "La misma otra vez"))] {
            y = self.field(c, rect(x, y, WIDE, 0.0), name, f);
        }
        let long = self.fields[PASSWORD].chars().count();
        let (text, color) = if long < self.begin.password_least {
            (format!("{} {}", self.t("At least", "Al menos"), self.begin.password_least) + self.t(" characters", " caracteres"), MUTED)
        } else if self.fields[AGAIN].is_empty() {
            return;
        } else if self.fields[AGAIN] != self.fields[PASSWORD] {
            (self.t("They are not the same yet", "Todavía no son iguales").into(), BAD)
        } else {
            (self.t("They are the same", "Son iguales").into(), OK)
        };
        c.text(x, y, &text, Style(13.0, false, color));
    }

    fn draw_review(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let mut y = self.title(c, x, y, self.t("Nothing has been written yet", "Todavía no se ha escrito nada"), self.t("This is what will be done. You can still go back.", "Esto es lo que se hará. Todavía puedes volver atrás."));
        let Some(p) = self.plan.clone() else { return };
        for (name, value, more) in [(self.t("Name", "Nombre"), &p.name, None), (self.t("Network", "Red"), &p.network, Some(format!("{}, {}, {}", p.card.port, p.card.mac, p.card.name))), (self.t("Keyboard", "Teclado"), &p.keyboard, None), (self.t("Time zone", "Zona horaria"), &p.zone, None)] {
            c.text(x, y, name, Style(15.0, false, MUTED));
            y = c.paragraph(x + 130.0, y, WIDE - 130.0, value, NORMAL);
            if let Some(m) = more {
                c.text(x + 130.0, y - 2.0, &c.short(&m, SMALL, WIDE - 130.0), SMALL);
                y += 20.0;
            }
            y += 6.0;
        }
        y += 8.0;
        let high: f32 = p.drives.iter().map(Self::high).sum();
        let r = rect(x, y, WIDE, high + 40.0);
        c.border(r, 10.0, 1.5, BAD);
        let two = p.drives.len() > 1;
        let title = if two { self.t("These two drives will be erased, and will have the same", "Estos dos discos se borrarán, y tendrán lo mismo") } else { self.t("This drive will be erased", "Este disco se borrará") };
        c.text(x + 20.0, y + 24.0, title, Style(15.0, true, BAD));
        if !p.unused.is_empty() {
            let text = format!("{} {}", p.unused, self.t("are not used", "sin usar"));
            c.text(x + WIDE - 18.0 - c.wide(&text, SMALL), y + 24.0, &text, SMALL);
        }
        let mut at = y + 34.0;
        for d in &p.drives {
            self.one_drive(c, rect(x, at, WIDE, Self::high(d)), d, None, true);
            at += Self::high(d);
        }
        y = r.bottom() + 20.0;
        if !p.others.is_empty() {
            let names: Vec<_> = p.others.iter().map(|d| format!("{}, {}", d.name, d.size_text)).collect();
            let mut lines = c.lines(&names.join(" · "), SMALL, WIDE - 40.0);
            if lines.len() > 2 {
                lines.truncate(2);
                lines[1].push('…');
            }
            let r = rect(x, y, WIDE, 46.0 + 19.0 * lines.len() as f32);
            c.border(r, 10.0, 1.0, LINE);
            c.text(x + 20.0, y + 23.0, self.t("These are not touched", "Estos no se tocan"), LABEL);
            for (n, l) in lines.iter().enumerate() {
                c.text(x + 20.0, y + 46.0 + 19.0 * n as f32, l, SMALL);
            }
        }
    }

    fn draw_progress(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let name = self.plan.as_ref().map(|p| p.drives.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(" + ")).unwrap_or_default();
        let title = c.short(&format!("{} {name}", self.t("Installing on", "Instalando en")), Style(28.0, true, TEXT), WIDE);
        let mut y = self.title(c, x, y, &title, self.t("Do not turn off the server. If the power fails, begin again: the other drives are not harmed.", "No apagues el servidor. Si se va la luz, empieza de nuevo: los demás discos no sufren."));
        // How far, only when it is known.
        let bar = rect(x, y, WIDE, 8.0);
        c.fill(bar, 4.0, FILL);
        if let Some((done, of)) = self.done.filter(|d| d.1 > 0) {
            let part = (done as f64 / of as f64).min(1.0);
            c.fill(rect(x, y, (WIDE * part as f32).max(8.0), 8.0), 4.0, ACCENT);
            c.text(x, y + 24.0, &format!("{} {} {} MB", done >> 20, self.t("of", "de"), of >> 20), SMALL);
            let part = format!("{} %", (part * 100.0) as u32);
            c.text(x + WIDE - c.wide(&part, SMALL), y + 24.0, &part, SMALL);
        }
        y += 60.0;
        let now = self.begin.steps.iter().position(|s| s.0 == self.step);
        for (n, (_, name)) in self.begin.steps.iter().enumerate() {
            let (done, on) = (now.is_some_and(|m| n < m), now == Some(n));
            if done {
                c.line((x + 3.0, y), (x + 7.0, y + 4.0), 2.0, OK);
                c.line((x + 7.0, y + 4.0), (x + 15.0, y - 5.0), 2.0, OK);
            } else if on {
                c.fill(rect(x + 5.0, y - 4.0, 8.0, 8.0), 4.0, ACCENT);
            }
            c.text(x + 30.0, y, name, Style(15.0, on, if done || on { TEXT } else { MUTED }));
            y += 38.0;
        }
    }

    fn draw_ready(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let mut y = self.title(c, x, y, self.t("Oxhive is installed", "Oxhive está instalado"), self.t("Take out the USB drive and restart. Then go on from another computer of the same network.", "Quita el USB y reinicia. Después, sigue desde otro equipo de la misma red."));
        let (address, may_change) = self.end.clone();
        if address.is_empty() {
            y = c.paragraph(x, y + 8.0, WIDE, self.t("The network gave no address. After restarting, this screen shows it as soon as there is one.", "La red no ha dado ninguna dirección. Después de reiniciar, esta pantalla la mostrará en cuanto haya una."), NORMAL);
        } else {
            let url = page(&address);
            let side = 190.0;
            let r = rect(x, y, side, side);
            c.border(r, 10.0, 1.0, LINE);
            if let Ok(q) = qrcodegen::QrCode::encode_text(&url, qrcodegen::QrCodeEcc::Medium) {
                // Whole pixels, and the four empty ones that are asked for around it.
                let dot = ((side * c.scale) / (q.size() + 8) as f32).floor() / c.scale;
                let from = (side - dot * q.size() as f32) / 2.0;
                let snap = |v: f32| (v * c.scale).round() / c.scale;
                let (fx, fy) = (snap(x + from), snap(y + from));
                for (qx, qy) in (0..q.size()).flat_map(|a| (0..q.size()).map(move |b| (a, b))) {
                    if q.get_module(qx, qy) {
                        c.fill(rect(fx + qx as f32 * dot, fy + qy as f32 * dot, dot, dot), 0.0, 0);
                    }
                }
            }
            let (tx, most) = (x + side + 32.0, WIDE - side - 32.0);
            c.text(tx, y + 34.0, self.t("Open this address", "Abre esta dirección"), SMALL);
            // Smaller if it is long.
            let mut size = 30.0;
            while size > 14.0 && c.wide(&url, Style(size, true, TEXT)) > most {
                size -= 1.0;
            }
            c.text(tx, y + 66.0, &url, Style(size, true, TEXT));
            let who = self.t("Come in as admin, with the password that you chose.", "Entra como admin, con la contraseña que elegiste.");
            let end = c.paragraph(tx, y + 100.0, most, who, SMALL);
            if may_change {
                c.paragraph(tx, end + 8.0, most, self.t("The network gives this address (DHCP) and may give another one after restarting: this screen will show it.", "Esta dirección la da la red (DHCP) y puede dar otra al reiniciar: esta pantalla la mostrará."), Style(13.0, false, WARN));
            }
            y += side;
        }
        y += 24.0;
        let r = rect(x, y, WIDE, 96.0);
        c.border(r, 10.0, 1.0, LINE);
        c.text(x + 20.0, y + 24.0, self.t("The browser will warn that it does not know the certificate", "El navegador avisará de que no conoce el certificado"), LABEL);
        c.paragraph(x + 20.0, y + 49.0, WIDE - 40.0, self.t("That is normal the first time. Before accepting it, compare its fingerprint with the one that this screen shows after restarting.", "Es lo normal la primera vez. Antes de aceptarlo, compara su huella con la que esta pantalla mostrará al reiniciar."), SMALL);
    }

    fn draw_stopped(&mut self, c: &mut Canvas, x: f32, y: f32) {
        let y = self.title(c, x, y, self.t("It could not be installed", "No se ha podido instalar"), self.t("The other drives were not touched. The one that was chosen may be half written.", "Los demás discos no se han tocado. El elegido puede haber quedado a medias."));
        let end = c.paragraph(x, y + 4.0, WIDE, &self.why.clone(), Style(15.0, false, BAD));
        c.paragraph(x, end + 14.0, WIDE, self.t("What happened is in /run/oxhive-install.log. Closing this opens a console.", "Lo que ha pasado está en /run/oxhive-install.log. Al cerrar esto se abre una consola."), SMALL);
    }
}

fn page(address: &str) -> String {
    if address.contains(':') { format!("https://[{address}]:8443") } else { format!("https://{address}:8443") }
}

fn capital(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
