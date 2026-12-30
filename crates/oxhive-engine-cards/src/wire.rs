// Own
//! What every card has at the side of its cable: a packet that goes out, those that came and have no place yet, and whether there is a cable.
use oxhive_engine_base::{Answer, Ask, Frame, Ns, Options, Packet, Refused, Request, Takes, state};
use oxhive_engine_pci as pci;

/// Whoever carries what a card asks for: a card of PCI has a `Cx` of its own.
pub trait Asks {
    fn ask(&mut self, ask: Ask, what: Request);
    fn forget(&mut self, ask: Ask);
    fn now(&mut self) -> Ns;
}
macro_rules! asks {
    ($cx:ty) => {
        impl Asks for $cx {
            fn ask(&mut self, ask: Ask, what: Request) {
                self.ask(ask, what);
            }
            fn forget(&mut self, ask: Ask) {
                self.forget(ask);
            }
            fn now(&mut self) -> Ns {
                self.now()
            }
        }
    };
}
asks!(oxhive_engine_base::Cx<'_>);
asks!(pci::Cx<'_, '_>);

/// How many packets are asked for at once. They wait here if the guest has no room for all, so it is also the most that waits.
pub const AT_ONCE: u16 = 32;

state! {
    pub struct Wire: "wire", version 1 {
        next: Ask,
        hears: Option<Ask>,
        /// Nobody will ever send it anything.
        deaf: bool,
        /// Those that it hears may have their sum still to be done, or be still whole.
        sum: bool,
        cut: bool,
        looks: Option<Ask>,
        /// The last thing that was said of the cable.
        up: bool,
        /// The one that goes out. It is asked for again where the machine goes on: a net may carry a packet twice, and nobody would send again one that was lost here.
        sends: Option<(Ask, Packet)>,
        /// They came, and the guest has no room for them.
        pub held: Vec<Packet>,
    }
}

/// What an answer was.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum News {
    /// There is something in `held`.
    Came,
    /// The one that was going out is out, or lost.
    Went,
    /// There is a cable, or not any more.
    Cable(bool),
    Nothing,
}

impl Default for Wire {
    fn default() -> Self {
        Wire { next: Ask(1), hears: None, deaf: false, sum: false, cut: false, looks: None, up: true, sends: None, held: Vec::new() }
    }
}

impl Wire {
    pub fn check(&self) -> Result<(), Refused> {
        // Another one comes only when there are none.
        if self.held.len() > AT_ONCE.into() {
            return Err(Refused::new("there are more packets waiting than a card keeps"));
        }
        Ok(())
    }
    /// Only the number of its requests goes on. It is taken that there is a cable until somebody says no.
    pub fn reset(&mut self, cx: &mut impl Asks) {
        for a in [self.hears, self.looks, self.sends.as_ref().map(|s| s.0)].into_iter().flatten() {
            cx.forget(a);
        }
        *self = Wire { next: self.next, ..Wire::default() };
        self.look(cx);
    }
    pub fn resume(&mut self, cx: &mut impl Asks) {
        if let Some(a) = self.hears {
            cx.ask(a, self.hear());
        }
        if let Some(a) = self.looks {
            cx.ask(a, Request::Link { seen: self.up });
        }
        if let Some((a, p)) = &self.sends {
            cx.ask(*a, transmit(p));
        }
    }
    fn hear(&self) -> Request {
        Request::Hear { most: AT_ONCE, takes: Takes { sum: self.sum, cut: self.cut } }
    }
    fn look(&mut self, cx: &mut impl Asks) {
        let a = self.next.take();
        self.looks = Some(a);
        cx.ask(a, Request::Link { seen: self.up });
    }

    pub fn is_up(&self) -> bool {
        self.up
    }
    /// Whether the last one has not gone yet.
    pub fn is_sending(&self) -> bool {
        self.sends.is_some()
    }
    /// Only when there is none on its way.
    pub fn send(&mut self, packet: Packet, cx: &mut impl Asks) {
        let a = self.next.take();
        self.sends = Some((a, packet.clone()));
        cx.ask(a, transmit(&packet));
    }
    /// The one on its way is not of this card any more.
    pub fn forget_sent(&mut self, cx: &mut impl Asks) {
        if let Some((a, _)) = self.sends.take() {
            cx.forget(a);
        }
    }
    /// At the end of each call that may change it: whether more packets are wanted. While some wait here no more are.
    pub fn listen(&mut self, wanted: bool, takes: Takes, cx: &mut impl Asks) {
        let wanted = wanted && !self.deaf && self.held.is_empty();
        if self.hears.is_some() && (!wanted || (self.sum, self.cut) != (takes.sum, takes.cut))
            && let Some(a) = self.hears.take()
        {
            cx.forget(a);
        }
        if wanted && self.hears.is_none() {
            let a = self.next.take();
            (self.hears, self.sum, self.cut) = (Some(a), takes.sum, takes.cut);
            cx.ask(a, self.hear());
        }
    }
    pub fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut impl Asks) -> News {
        if self.sends.as_ref().is_some_and(|s| s.0 == ask) {
            self.sends = None;
            News::Went
        } else if self.hears == Some(ask) {
            self.hears = None;
            match answer {
                Answer::Packets(all) => {
                    self.held.extend(all.iter().take(AT_ONCE.into()).cloned());
                    News::Came
                }
                _ => {
                    self.deaf = true;
                    News::Nothing
                }
            }
        } else if self.looks == Some(ask) {
            self.looks = None;
            match answer {
                Answer::Link(up) => {
                    let news = *up != self.up;
                    self.up = *up;
                    self.look(cx);
                    if news { News::Cable(*up) } else { News::Nothing }
                }
                // Nobody will ever say: it is as it is.
                _ => News::Nothing,
            }
        } else {
            News::Nothing
        }
    }
}

fn transmit(p: &Packet) -> Request {
    Request::Transmit { bytes: Frame::Own(p.bytes.clone()), work: p.work }
}

/// The address of a card, as a person writes it.
pub fn address(text: &str) -> Option<[u8; 6]> {
    let mut parts = text.split([':', '-']);
    let mut mac = [0; 6];
    for b in &mut mac {
        let t = parts.next()?;
        // Without this a sign would be taken.
        if t.is_empty() || t.len() > 2 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *b = u8::from_str_radix(t, 16).ok()?;
    }
    parts.next().is_none().then_some(mac)
}

/// The one of the options, or that of the first card of a machine.
pub fn address_of(options: &Options) -> Result<[u8; 6], Refused> {
    match options.text("mac") {
        None => Ok([0x52, 0x54, 0, 0x12, 0x34, 0x56]),
        Some(mac) => address(mac).ok_or_else(|| Refused::new(format!("mac={mac}: that is no address of a card"))),
    }
}
