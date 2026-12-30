// Public: Intel I/O Controller Hub 9 (ICH9) Family datasheet, 316972-004, August 2008, 19
// Spec: docs/engine-specs/pc-machines.md
//! The SMBus of a `q35` machine: function 1f.3.
use crate::host::{byte, touches};
use crate::smbus::{self, Smbus};
use crate::{About, Bar, Cx, Function, Pci, Seat, Wide};
use oxhive_engine_base::{Kind, Options, Place, Refused, Reset, Size, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Smb>>();

state! {
    pub struct SmbState: "ich9-smbus", version 1 {
        bus: Smbus,
        /// Its ports answer. The register is only looked at when it is written: at first they do, although it says no.
        on: bool,
    }
}

pub struct Smb {
    s: SmbState,
}

const HOST: usize = 0x40;
const ON: u8 = 1;
const RESET: u8 = 8;

impl Function for Smb {
    const NAME: &'static str = "ich9-smbus";
    type Setup = ();
    type State = SmbState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Smb { s: SmbState { bus: Smbus::new(), on: true } })
    }
    fn about(&self, _: &Seat) -> About {
        About { vendor: 0x8086, device: 0x2930, revision: 2, class: 0x0c_05_00, pin: Some(0), bars: vec![Bar::new(4, Wide::Ports, smbus::area())], ..About::default() }
    }
    fn state(&mut self) -> &mut SmbState {
        &mut self.s
    }
    fn check(&self, s: &SmbState) -> Result<(), Refused> {
        s.bus.check()
    }

    fn resume(&mut self, cx: &mut Cx) {
        cx.pin(self.s.bus.interrupt());
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = SmbState { bus: Smbus::new(), on: true };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        if !self.s.on {
            return u64::MAX;
        }
        let value = self.s.bus.read(place.at);
        self.resume(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if self.s.on {
            self.s.bus.write(place.at, value as u8);
            self.resume(cx);
        }
    }
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx) {
        if touches(at, len, HOST, 1) {
            let host = byte(cx, HOST);
            self.s.on = host & ON != 0;
            if host & RESET != 0 {
                self.s.bus = Smbus::new();
                cx.set_config(HOST, &[host & !RESET]);
                self.resume(cx);
            }
        }
    }
}
