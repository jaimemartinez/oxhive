// Own
// Spec: docs/engine-specs/ui-input.md
//! Who gets what a person does. All the keyboards and pointers of a machine say here what they take, and each key or move goes to one of them only: the one that began to listen last of those that take it, since that is the
//! one that the guest got ready last. Whoever has a person in front ([`Person`]) says here what they do.
use crate::keys::Key;
use oxhive_engine_base::{Answer, Back, Input, Outside, Request, Tell, Token, inputs, lights};
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// So many things wait for a device that does not ask for them. What comes after is lost, but never that a key was let go.
const WAITS: usize = 1024;

/// One that is told when the lights or the pointer of the machine change.
pub type Watcher = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Taker {
    number: u64,
    name: String,
    /// The kinds that it has asked for since it began, and what it is waiting for now.
    takes: u8,
    asked: Vec<(Token, u8)>,
    waits: VecDeque<(u8, Input)>,
    /// What is down in it.
    down: BTreeSet<Held>,
    lights: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    Key(u32),
    Button(u8),
}

#[derive(Default)]
struct All {
    /// The first one is that that began last.
    takers: Vec<(Taker, Option<Back>)>,
    next: u64,
    /// While the machine is stopped nothing goes in.
    stopped: bool,
    /// What was down when it stopped, that was let go since.
    let_go: Vec<(u64, Held)>,
}

/// What the keyboards and pointers of a machine listen to.
#[derive(Default)]
pub struct Inputs {
    all: Mutex<All>,
    watchers: Mutex<Vec<Watcher>>,
}

/// One of the pointers, as it is told in the lists.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pointer {
    pub number: u64,
    pub name: String,
    pub current: bool,
    pub place: bool,
}

/// Nobody takes that.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Nobody;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type Gone = Vec<(Back, Token, Answer)>;

impl All {
    fn place_of(&self, number: u64) -> Option<usize> {
        self.takers.iter().position(|t| t.0.number == number)
    }
    /// The first one that takes any of those kinds.
    fn first(&self, kinds: u8) -> Option<usize> {
        self.takers.iter().position(|t| t.0.takes & kinds != 0)
    }
    /// Which kind it is, and for whom.
    fn whose(&self, what: &Input) -> Option<(usize, u8)> {
        let kinds = match what {
            Input::Key { .. } => inputs::KEYS,
            Input::Move { .. } => inputs::MOVES,
            Input::At { .. } => inputs::PLACES,
            // They go with the pointer.
            _ => inputs::MOVES | inputs::PLACES,
        };
        let at = self.first(kinds)?;
        let takes = self.takers[at].0.takes & kinds;
        Some((at, if takes & inputs::PLACES != 0 { inputs::PLACES } else { takes }))
    }
    fn give(&mut self, at: usize, kind: u8, what: Input) {
        let taker = &mut self.takers[at].0;
        let held = match what {
            Input::Key { usage, down } => Some((Held::Key(usage), down)),
            Input::Button { button, down } => Some((Held::Button(button), down)),
            _ => None,
        };
        // Two moves are only one, and the last place is the one that counts.
        match (taker.waits.back_mut(), &what) {
            (Some((_, Input::Move { right, down })), Input::Move { right: r, down: d }) => {
                (*right, *down) = (right.saturating_add(*r), down.saturating_add(*d));
                return;
            }
            (Some((_, last @ Input::At { .. })), Input::At { .. }) => {
                *last = what;
                return;
            }
            _ => {}
        }
        // Each one that is held had its room when it was pressed, so there is always some for letting it go.
        let room = taker.waits.len() + taker.down.len() < WAITS;
        match held {
            Some((held, true)) if room => {
                taker.down.insert(held);
            }
            Some((held, false)) if taker.down.remove(&held) => {}
            None if room => {}
            _ => return,
        }
        taker.waits.push_back((kind, what));
    }
    /// What each one asked for and is there.
    fn go(&mut self) -> Gone {
        let mut gone = Vec::new();
        if self.stopped {
            return gone;
        }
        for (taker, back) in &mut self.takers {
            let Some(back) = back else { continue };
            taker.asked.retain(|(token, kinds)| {
                let mut some = Vec::new();
                taker.waits.retain(|(kind, what)| {
                    let its = kind & kinds != 0;
                    if its {
                        some.push(*what);
                    }
                    !its
                });
                if !some.is_empty() {
                    gone.push((back.clone(), *token, Answer::Input(some.into())));
                }
                some.is_empty()
            });
        }
        gone
    }
}

fn send(gone: Gone) {
    // With no lock held, as whoever answers waits for the one of the device.
    gone.into_iter().for_each(|(back, token, answer)| back.answer(token, answer));
}

impl Inputs {
    pub fn new() -> Arc<Inputs> {
        Arc::default()
    }
    /// What a keyboard or a pointer has outside: it is put with `Machine::set_outside`.
    pub fn outside(self: &Arc<Self>, name: &str, back: Back) -> Box<dyn Outside> {
        Box::new(self.end(name, Some(back)))
    }
    #[cfg(test)]
    pub(crate) fn outside_of_trial(self: &Arc<Self>, name: &str) -> Box<dyn Outside> {
        Box::new(self.end(name, None))
    }
    fn end(self: &Arc<Self>, name: &str, back: Option<Back>) -> End {
        let mut all = lock(&self.all);
        all.next += 1;
        let number = all.next;
        all.takers.push((Taker { number, name: name.into(), ..Taker::default() }, back));
        End { inputs: self.clone(), number }
    }
    /// `Err` if one of them has nobody who takes it, and then none goes. While the machine is stopped they are lost.
    pub fn does(&self, what: &[Input]) -> Result<(), Nobody> {
        let mut all = lock(&self.all);
        if what.iter().any(|w| all.whose(w).is_none()) {
            return Err(Nobody);
        }
        for w in what {
            if let Some((at, kind)) = all.whose(w) {
                all.does(at, kind, *w);
            }
        }
        let gone = all.go();
        drop(all);
        send(gone);
        Ok(())
    }
    /// With the machine stopped nothing goes in. What was let go meanwhile is told when it goes on.
    pub fn stop(&self, stopped: bool) {
        let mut all = lock(&self.all);
        all.stopped = stopped;
        if !stopped {
            for (number, held) in std::mem::take(&mut all.let_go) {
                if let Some(at) = all.place_of(number) {
                    all.let_go_of(at, held);
                }
            }
        }
        let gone = all.go();
        drop(all);
        send(gone);
    }
    /// Whether the pointer goes to a place of the screen, instead of only moving.
    pub fn has_place(&self) -> bool {
        let all = lock(&self.all);
        all.first(inputs::MOVES | inputs::PLACES).is_some_and(|at| all.takers[at].0.takes & inputs::PLACES != 0)
    }
    /// Those of the keyboard that takes the keys (`lights`).
    pub fn lights(&self) -> u8 {
        let all = lock(&self.all);
        all.first(inputs::KEYS).map_or(0, |at| all.takers[at].0.lights)
    }
    /// It is called, by any thread and with locks held, when what these two say may have changed: it may only wake somebody up.
    pub fn watch(&self, tell: Watcher) {
        lock(&self.watchers).push(tell);
    }
    /// The first one is that that works.
    pub fn pointers(&self) -> Vec<Pointer> {
        let all = lock(&self.all);
        let mut current = true;
        let pointers = all.takers.iter().filter(|t| t.0.takes & (inputs::MOVES | inputs::PLACES) != 0);
        pointers.map(|(t, _)| Pointer { number: t.number, name: t.name.clone(), current: std::mem::take(&mut current), place: t.takes & inputs::PLACES != 0 }).collect()
    }
    /// That one works from now on.
    pub fn choose(&self, number: u64) -> Result<(), Nobody> {
        let mut all = lock(&self.all);
        let at = all.place_of(number).ok_or(Nobody)?;
        if all.takers[at].0.takes & (inputs::MOVES | inputs::PLACES) == 0 {
            return Err(Nobody);
        }
        all.takers[..=at].rotate_right(1);
        drop(all);
        self.tell();
        Ok(())
    }
    fn tell(&self) {
        lock(&self.watchers).iter().for_each(|w| w());
    }
}

impl All {
    fn does(&mut self, at: usize, kind: u8, what: Input) {
        if !self.stopped {
            return self.give(at, kind, what);
        }
        let held = match what {
            Input::Key { usage, down: false } => Held::Key(usage),
            Input::Button { button, down: false } => Held::Button(button),
            _ => return,
        };
        let taker = &self.takers[at].0;
        // As each one is held once, they are no more than there are down.
        if taker.down.contains(&held) && !self.let_go.contains(&(taker.number, held)) {
            self.let_go.push((taker.number, held));
        }
    }
    fn let_go_of(&mut self, at: usize, held: Held) {
        let takes = self.takers[at].0.takes;
        match held {
            Held::Key(usage) => self.give(at, inputs::KEYS, Input::Key { usage, down: false }),
            Held::Button(button) => self.give(at, takes & (inputs::MOVES | inputs::PLACES), Input::Button { button, down: false }),
        }
    }
}

/// That of one device.
struct End {
    inputs: Arc<Inputs>,
    number: u64,
}

impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Input { with } = what else { return None };
        let mut all = lock(&self.inputs.all);
        let at = all.place_of(self.number)?;
        let taker = &mut all.takers[at].0;
        let begins = with & !taker.takes != 0;
        taker.takes |= with;
        // What waited for it goes at once.
        let mut some = Vec::new();
        taker.waits.retain(|(kind, what)| {
            if kind & with != 0 {
                some.push(*what);
            }
            kind & with == 0
        });
        let some = if all.stopped { Vec::new() } else { some };
        if some.is_empty() {
            all.takers[at].0.asked.push((token, with));
        }
        if begins {
            all.takers[..=at].rotate_right(1);
            drop(all);
            self.inputs.tell();
        }
        (!some.is_empty()).then(|| Answer::Input(some.into()))
    }
    fn forget(&mut self, token: Token) {
        let mut all = lock(&self.inputs.all);
        let Some(at) = all.place_of(self.number) else { return };
        let taker = &mut all.takers[at].0;
        let Some(n) = taker.asked.iter().position(|a| a.0 == token) else { return };
        let (_, kinds) = taker.asked.remove(n);
        // It does not listen any more: what waited and what was down were of before.
        taker.takes &= !kinds;
        taker.waits.retain(|w| w.0 & kinds == 0);
        taker.down.retain(|h| if matches!(h, Held::Key(_)) { kinds & inputs::KEYS == 0 } else { kinds & (inputs::MOVES | inputs::PLACES) == 0 });
        if taker.takes == 0 {
            all.takers[at..].rotate_left(1);
        }
        drop(all);
        self.inputs.tell();
    }
    fn tell(&mut self, what: Tell) {
        if let Tell::Lights(on) = what {
            let mut all = lock(&self.inputs.all);
            if let Some(at) = all.place_of(self.number) {
                all.takers[at].0.lights = on;
            }
            drop(all);
            self.inputs.tell();
        }
    }
}

impl Drop for End {
    fn drop(&mut self) {
        let mut all = lock(&self.inputs.all);
        all.takers.retain(|t| t.0.number != self.number);
        all.let_go.retain(|l| l.0 != self.number);
        drop(all);
        self.inputs.tell();
    }
}

/// Somebody in front of a screen: what they hold down is theirs, and is let go when they go away.
pub struct Person {
    inputs: Weak<Inputs>,
    keys: BTreeSet<u32>,
    buttons: u8,
}

/// The bits of the buttons of VNC, with the numbers that a device knows.
const BUTTONS: [(u8, u8); 3] = [(1, 0), (2, 2), (4, 1)];

impl Person {
    pub fn new(inputs: &Arc<Inputs>) -> Person {
        Person { inputs: Arc::downgrade(inputs), keys: BTreeSet::new(), buttons: 0 }
    }
    fn does(&self, what: &[Input]) {
        if let Some(inputs) = self.inputs.upgrade() {
            // Whoever has no keyboard is not heard.
            let _ = inputs.does(what);
        }
    }
    /// One that is pressed again repeats, and one that was not pressed is not let go.
    pub fn key(&mut self, key: Key, down: bool) {
        let was = if down { !self.keys.insert(key.usage) } else { !self.keys.remove(&key.usage) };
        if key.usage != 0 && (down || !was) {
            self.does(&[Input::Key { usage: key.usage, down }]);
        }
    }
    pub fn holds(&self, usage: u32) -> bool {
        self.keys.contains(&usage)
    }
    /// What the lights of the machine say, as this kind of person knows them: 1 of the scroll, 2 of the numbers and 4 of the capitals.
    pub fn lights(&self) -> u8 {
        let on = self.inputs.upgrade().map_or(0, |i| i.lights());
        [(lights::SCROLL, 1), (lights::NUMBERS, 2), (lights::CAPITALS, 4)].iter().fold(0, |all, (ours, its)| all | if on & ours != 0 { *its } else { 0 })
    }
    /// `at` is where the pointer is in a screen of that size, or how much it moved. `buttons` are the bits of VNC.
    pub fn pointer(&mut self, at: Result<(i32, i32), (i32, i32)>, (width, height): (u16, u16), buttons: u8) {
        let mut all = Vec::new();
        match at {
            Ok((x, y)) => all.push(Input::At { x: place(x, width), y: place(y, height) }),
            Err((0, 0)) => {}
            Err((right, down)) => all.push(Input::Move { right, down }),
        }
        for (bit, button) in BUTTONS {
            if (buttons ^ self.buttons) & bit != 0 {
                all.push(Input::Button { button, down: buttons & bit != 0 });
            }
        }
        // A wheel is a button that is pressed once for each notch.
        for (bit, away, right) in [(8, 1, 0), (16, -1, 0), (32, 0, -1), (64, 0, 1)] {
            if buttons & !self.buttons & bit != 0 {
                all.push(Input::Wheel { away, right });
            }
        }
        self.buttons = buttons;
        if !all.is_empty() {
            self.does(&all);
        }
    }
    pub fn let_all_go(&mut self) {
        let keys = std::mem::take(&mut self.keys).into_iter().map(|usage| Input::Key { usage, down: false });
        let held = std::mem::take(&mut self.buttons);
        let buttons = BUTTONS.into_iter().filter(|b| held & b.0 != 0).map(|b| Input::Button { button: b.1, down: false });
        // One by one: the pointer may be there without a keyboard.
        keys.chain(buttons).for_each(|w| self.does(&[w]));
    }
}

impl Drop for Person {
    fn drop(&mut self) {
        self.let_all_go();
    }
}

/// A place in a row of so many points: the last one is the edge. In one of none it is the middle.
pub fn place(at: i32, points: u16) -> u16 {
    match i64::from(points) - 1 {
        ..=0 => Input::EDGE / 2,
        last => (i64::from(at).clamp(0, last) * i64::from(Input::EDGE) / last) as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys;
    use oxhive_engine_base::Ask;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct One {
        end: End,
        n: u16,
    }
    impl One {
        fn asks(&mut self, with: u8) -> Vec<Input> {
            self.n += 1;
            match self.end.ask(self.token(), Request::Input { with }) {
                Some(Answer::Input(all)) => all.to_vec(),
                _ => Vec::new(),
            }
        }
        fn token(&self) -> Token {
            Token { epoch: 0, ask: Ask(self.n.into()) }
        }
    }
    fn one(inputs: &Arc<Inputs>, name: &str) -> One {
        One { end: inputs.end(name, None), n: 0 }
    }
    fn a(down: bool) -> Input {
        Input::Key { usage: 7 << 16 | 4, down }
    }

    #[test]
    fn each_thing_goes_to_one() {
        let inputs = Inputs::new();
        let told = Arc::new(AtomicUsize::new(0));
        let t = told.clone();
        inputs.watch(Box::new(move || {
            t.fetch_add(1, Ordering::Relaxed);
        }));
        let (mut ps2, mut tablet) = (one(&inputs, "ps2"), one(&inputs, "tablet"));
        assert_eq!(inputs.does(&[a(true)]), Err(Nobody));
        assert!(ps2.asks(inputs::KEYS).is_empty() && ps2.asks(inputs::MOVES).is_empty());
        assert!(!inputs.has_place());
        let mut person = Person::new(&inputs);
        // The guest gets the tablet ready, and it is the pointer from then on.
        assert!(tablet.asks(inputs::PLACES).is_empty());
        assert!(inputs.has_place() && told.load(Ordering::Relaxed) == 3);
        person.pointer(Ok((799, 0)), (800, 600), 1);
        person.pointer(Ok((0, 300)), (800, 600), 8);
        person.key(keys::by_name("a").unwrap(), true);
        let at = |x, y| Input::At { x, y };
        let last = [at(Input::EDGE, 0), Input::Button { button: 0, down: true }, at(0, 16410), Input::Button { button: 0, down: false }, Input::Wheel { away: 1, right: 0 }];
        assert_eq!(tablet.asks(inputs::PLACES), last);
        assert_eq!(ps2.asks(inputs::KEYS), [a(true)]);
        assert!(ps2.asks(inputs::MOVES).is_empty());
        assert_eq!(inputs.pointers().iter().map(|p| (p.name.as_str(), p.current, p.place)).collect::<Vec<_>>(), [("tablet", true, true), ("ps2", false, false)]);
        inputs.choose(ps2.end.number).unwrap();
        assert!(!inputs.has_place() && inputs.choose(99).is_err());
        inputs.choose(tablet.end.number).unwrap();
        // The tablet is taken out. Who goes lets the key go.
        drop(tablet);
        assert!(!inputs.has_place());
        ps2.end.tell(Tell::Lights(lights::NUMBERS | lights::SCROLL));
        assert_eq!(person.lights(), 3);
        drop(person);
        assert_eq!(ps2.asks(inputs::KEYS), [a(false)]);
    }

    /// Must not 20: one that never asks. And what was pressed is always let go.
    #[test]
    fn what_waits_has_a_limit() {
        let inputs = Inputs::new();
        let mut ps2 = one(&inputs, "ps2");
        ps2.asks(inputs::KEYS | inputs::MOVES);
        for n in 0..5000 {
            inputs.does(&[Input::Key { usage: 7 << 16 | (4 + n % 90), down: true }]).unwrap();
            inputs.does(&[Input::Wheel { away: 1, right: 0 }]).unwrap();
        }
        for n in 0..5000 {
            inputs.does(&[Input::Key { usage: 7 << 16 | (4 + n % 90), down: false }]).unwrap();
        }
        assert!(lock(&inputs.all).takers[0].0.waits.len() <= WAITS);
        let mut down = BTreeSet::new();
        for w in ps2.asks(inputs::KEYS | inputs::MOVES) {
            if let Input::Key { usage, down: is } = w {
                assert!(if is { down.insert(usage) || true } else { down.remove(&usage) });
            }
        }
        assert!(down.is_empty());
        // Moves are only one.
        (0..5000).for_each(|_| inputs.does(&[Input::Move { right: 1, down: -1 }]).unwrap());
        assert_eq!(ps2.asks(inputs::MOVES), [Input::Move { right: 5000, down: -5000 }]);
    }

    #[test]
    fn a_stopped_machine() {
        let inputs = Inputs::new();
        let mut ps2 = one(&inputs, "ps2");
        ps2.asks(inputs::KEYS);
        inputs.does(&[a(true)]).unwrap();
        assert_eq!(ps2.asks(inputs::KEYS), [a(true)]);
        inputs.stop(true);
        for down in [false, true, false] {
            inputs.does(&[a(down)]).unwrap();
        }
        assert!(ps2.asks(inputs::KEYS).is_empty());
        inputs.stop(false);
        assert_eq!(ps2.asks(inputs::KEYS), [a(false)]);
        // It starts again: it is told nothing of before.
        inputs.does(&[a(true)]).unwrap();
        ps2.asks(inputs::MOVES);
        let token = Token { epoch: 0, ask: Ask(2) };
        ps2.end.forget(token);
        assert_eq!((place(5, 0), place(-3, 100), place(100, 100)), (0x3fff, 0, 0x7fff));
    }
}
