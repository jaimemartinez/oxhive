// Own
//! A device of any kind, held with a copy of its state from after its last call.
use crate::device::{Answer, Cx, Device, Opt, Options, Reset, Shape};
use crate::memory::Memory;
use crate::state::State;
use crate::words::{Ask, Place, Refused, Size};
use std::any::Any;
use std::borrow::Cow;

/// All that can enter a device.
#[derive(Debug)]
pub(crate) enum In {
    Read(Place, Size),
    Write(Place, Size, u64),
    Line(u16, bool),
    Message(u16, u64, u64),
    Due(u16),
    Answered(Ask, Answer),
    Reset(Reset),
}

pub(crate) trait Kept: Send {
    /// May panic, and then `back`.
    fn call(&mut self, what: &In, cx: &mut Cx<'_>) -> u64;
    fn back(&mut self, cx: &mut Cx<'_>);
    /// A new one, when not even `back` works.
    fn fresh(&mut self, cx: &mut Cx<'_>) -> Result<(), Refused>;
    fn bytes(&self) -> Vec<u8>;
    /// May panic.
    fn stays(&self) -> Option<Cow<'static, str>>;
    /// Changes nothing.
    fn read_state(&self, bytes: &[u8]) -> Result<Box<dyn Any + Send>, Refused>;
    /// What `read_state` gave.
    fn put(&mut self, state: Box<dyn Any + Send>, cx: &mut Cx<'_>);
}

struct Keeper<D: Device> {
    device: D,
    setup: D::Setup,
    kept: D::State,
}

impl<D: Device> Kept for Keeper<D> {
    fn call(&mut self, what: &In, cx: &mut Cx<'_>) -> u64 {
        let d = &mut self.device;
        let mut value = 0;
        match what {
            In::Read(place, size) => value = d.read(*place, *size, cx),
            In::Write(place, size, v) => d.write(*place, *size, *v, cx),
            In::Line(line, high) => d.line(*line, *high, cx),
            In::Message(line, at, data) => d.message(*line, *at, *data, cx),
            In::Due(timer) => d.due(*timer, cx),
            In::Answered(ask, answer) => d.answered(*ask, answer, cx),
            In::Reset(why) => d.reset(*why, cx),
        }
        d.keep(&mut self.kept);
        value
    }
    fn back(&mut self, cx: &mut Cx<'_>) {
        self.device.put(self.kept.clone());
        self.device.resume(cx);
    }
    fn fresh(&mut self, cx: &mut Cx<'_>) -> Result<(), Refused> {
        self.device = D::new(self.setup.clone())?;
        self.device.reset(Reset::On, cx);
        self.kept = self.device.state().clone();
        self.device.keep(&mut self.kept);
        Ok(())
    }
    fn bytes(&self) -> Vec<u8> {
        self.kept.to_bytes()
    }
    fn stays(&self) -> Option<Cow<'static, str>> {
        self.device.stays()
    }
    fn read_state(&self, bytes: &[u8]) -> Result<Box<dyn Any + Send>, Refused> {
        let state = D::State::from_bytes(bytes)?;
        self.device.check(&state)?;
        Ok(Box::new(state))
    }
    fn put(&mut self, state: Box<dyn Any + Send>, cx: &mut Cx<'_>) {
        if let Ok(state) = state.downcast::<D::State>() {
            self.kept = *state;
        }
        self.back(cx);
    }
}

/// A device that is made and waits for a machine.
pub struct Made {
    pub(crate) kept: Box<dyn Kept>,
    shape: Shape,
    memory: Option<Memory>,
}

impl Made {
    pub fn of<D: Device>(setup: D::Setup) -> Result<Made, Refused> {
        let mut device = D::new(setup.clone())?;
        let (shape, memory, mut kept) = (device.shape(), device.memory(), device.state().clone());
        device.keep(&mut kept);
        Ok(Made { kept: Box::new(Keeper { device, setup, kept }), shape, memory })
    }
    pub fn shape(&self) -> &Shape {
        &self.shape
    }
    pub(crate) fn parts(self) -> (Box<dyn Kept>, Shape, Option<Memory>) {
        (self.kept, self.shape, self.memory)
    }
}

/// A kind of device, for the list of those that there are. Each folder has one: `pub static KIND: Kind = Kind::of::<Serial>();`
#[derive(Debug)]
pub struct Kind {
    pub name: &'static str,
    pub options: &'static [Opt],
    make: fn(&Options) -> Result<Made, Refused>,
    /// The laws of `trial`, with these bytes. For a fuzzer.
    #[cfg(feature = "trials")]
    pub trial: fn(&[u8]),
}

impl Kind {
    pub const fn of<D: Device>() -> Kind {
        Kind {
            name: D::NAME,
            options: D::OPTIONS,
            make: |options| Made::of::<D>(D::setup(options)?),
            #[cfg(feature = "trials")]
            trial: |bytes| crate::trial::feed::<D>(bytes),
        }
    }
    pub fn make(&self, options: &Options) -> Result<Made, Refused> {
        if let Some((name, _)) = options.0.iter().find(|(n, _)| !self.options.iter().any(|o| o.name == n)) {
            return Err(Refused::new(format!("{} has no option {name}", self.name)));
        }
        (self.make)(options)
    }
}
