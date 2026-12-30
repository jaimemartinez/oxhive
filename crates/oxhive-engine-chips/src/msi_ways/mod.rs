// Own
//! Which way goes an interrupt that is a message in a machine where several listen to them: each one has its piece of the memory, and what is written nowhere of theirs is written in the memory, as any other word of a device.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ways>();

state! {
    /// It keeps nothing.
    pub struct WaysState: "msi-ways", version 1 {
        nothing: bool,
    }
}

/// A piece for each one: where it is, and how long. Its number is that of its line out.
#[derive(Clone, Debug, Default)]
pub struct WaysSetup(pub Vec<(u64, u64)>);

pub struct Ways {
    /// By where they are, with the line of each one.
    all: Vec<(u64, u64, u16)>,
    s: WaysState,
}

impl Device for Ways {
    const NAME: &'static str = "msi-ways";
    type Setup = WaysSetup;
    type State = WaysState;

    fn setup(_: &Options) -> Result<WaysSetup, Refused> {
        Ok(WaysSetup::default())
    }
    fn new(setup: WaysSetup) -> Result<Self, Refused> {
        let mut all = Vec::with_capacity(setup.0.len());
        for (n, (at, len)) in setup.0.iter().enumerate() {
            let line = u16::try_from(n).map_err(|_| Refused::new("there are too many that listen to messages"))?;
            all.push((*at, *len, line));
        }
        all.sort_unstable();
        let bad = all.iter().any(|(at, len, _)| *len == 0 || at.checked_add(*len).is_none()) || all.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0);
        if bad { Err(Refused::new("two that listen to messages are in the same place")) } else { Ok(Ways { all, s: WaysState { nothing: false } }) }
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![Lines { name: "messages", first: 0, count: 1 }], lines_out: vec![Lines { name: "ways", first: 0, count: self.all.len() as u16 }] }
    }
    fn state(&mut self) -> &mut WaysState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s.nothing = false;
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _place: Place, _size: Size, _value: u64, _cx: &mut Cx) {}
    fn message(&mut self, _line: u16, at: u64, data: u64, cx: &mut Cx) {
        let next = self.all.partition_point(|w| w.0 <= at);
        match next.checked_sub(1).map(|n| self.all[n]) {
            Some((first, len, line)) if at - first < len => cx.send(line, at - first, data),
            // Where there is no memory it is lost, as it would be in the bus.
            _ => drop(cx.memory().write(at, &(data as u32).to_le_bytes())),
        }
    }
}
