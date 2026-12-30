// Spec: docs/engine-specs/loongarch-virt.md
// Public: Devicetree binding `loongson,pch-msi-1.0`
//! Where the devices of a LoongArch write their messages: the low byte of what is written is the input of the extended controller that asks.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Msi>();

state! {
    /// It keeps nothing.
    pub struct MsiState: "loongarch_pch_msi", version 1 {
        nothing: bool,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MsiSetup {
    /// The first input that they can say, and how many.
    pub first: u16,
    pub count: u16,
}

pub struct Msi {
    setup: MsiSetup,
    s: MsiState,
}

impl Msi {
    fn comes(&self, data: u64, cx: &mut Cx) {
        let n = data as u8;
        // One that nobody gives does nothing.
        if u16::from(n).checked_sub(self.setup.first).is_some_and(|n| n < self.setup.count) {
            cx.send(0, 0, n.into());
        }
    }
}

impl Device for Msi {
    const NAME: &'static str = "loongarch_pch_msi";
    type Setup = MsiSetup;
    type State = MsiState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "msi_irq_base", kind: "number", about: "the first interrupt that a message can say" },
        Opt { name: "msi_irq_num", kind: "number", about: "how many: 1 to 255" },
    ];
    fn setup(options: &Options) -> Result<MsiSetup, Refused> {
        Ok(MsiSetup { first: options.fitting("msi_irq_base")?.unwrap_or(32), count: options.fitting("msi_irq_num")?.unwrap_or(224) })
    }
    fn new(setup: MsiSetup) -> Result<Self, Refused> {
        if !(1..=255).contains(&setup.count) || setup.first > 256 - setup.count {
            return Err(Refused::new(format!("msi_irq_num={}: from {} on there are not so many", setup.count, setup.first)));
        }
        Ok(Msi { setup, s: MsiState { nothing: false } })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("loongarch_pch_msi", 8)],
            lines_in: vec![Lines { name: "messages", first: 0, count: 1 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut MsiState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s.nothing = false;
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _place: Place, _size: Size, value: u64, cx: &mut Cx) {
        self.comes(value, cx);
    }
    fn message(&mut self, _line: u16, _at: u64, data: u64, cx: &mut Cx) {
        self.comes(data, cx);
    }
}
