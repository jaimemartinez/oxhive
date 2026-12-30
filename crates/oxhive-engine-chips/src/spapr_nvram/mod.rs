// Spec: docs/engine-specs/pseries-vio.md
// Public: Linux on Power Architecture Reference, "NVRAM Functions"; IEEE 1275 CHRP binding, "NVRAM partitions"
//! The memory of a `pseries` machine that stays when it is turned off, where the firmware has its variables. The guest reads and writes it with calls to the firmware, that come here by an area that no guest sees: its bytes one after another.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<SpaprNvram>();

pub const LEAST: usize = 8 << 10;
pub const MOST: usize = 1 << 20;
pub const USUAL: usize = 64 << 10;

state! {
    pub struct SpaprNvramState: "spapr_nvram", version 1 {
        buf: Buffer,
    }
}

/// What it has when it is made.
#[derive(Clone, Debug)]
pub struct Contents(pub Vec<u8>);

impl Contents {
    /// With these variables, each one as `name=value`, for a firmware that has not written there yet. Without any, zeros.
    pub fn with(len: usize, variables: &[String]) -> Result<Contents, Refused> {
        Ok(Contents(if variables.is_empty() { vec![0; len] } else { partitions(len, 2048, variables)? }))
    }
}

/// The partition of the variables, that has so many bytes if they are enough, and one with the rest.
pub fn partitions(len: usize, least: usize, variables: &[String]) -> Result<Vec<u8>, Refused> {
    let mut all = vec![0; len];
    let text: Vec<u8> = variables.iter().flat_map(|v| v.bytes().chain([0])).chain([0]).collect();
    // Its head has 16 bytes.
    let first = (text.len() + 16).next_multiple_of(16).max(least);
    if first + 16 > len {
        return Err(Refused::new("NVRAM is too small. Try to pass less data to -prom-env"));
    }
    all[..16].copy_from_slice(&head(0x70, first, "system"));
    all[16..16 + text.len()].copy_from_slice(&text);
    all[first..first + 16].copy_from_slice(&head(0x7f, len - first, "free"));
    Ok(all)
}

/// What a partition begins with: its kind, a sum, how long it is in pieces of 16 bytes, and its name.
pub fn head(kind: u8, len: usize, name: &str) -> [u8; 16] {
    let mut h = [0; 16];
    h[0] = kind;
    h[2..4].copy_from_slice(&((len / 16) as u16).to_be_bytes());
    h[4..4 + name.len()].copy_from_slice(name.as_bytes());
    // What goes over the byte is added to it.
    h[1] = h.iter().fold(0u16, |sum, b| (sum + u16::from(*b)) % 256 + (sum + u16::from(*b)) / 256) as u8;
    h
}

pub struct SpaprNvram(SpaprNvramState);

impl Device for SpaprNvram {
    const NAME: &'static str = "spapr-nvram";
    type Setup = Contents;
    type State = SpaprNvramState;

    fn setup(_: &Options) -> Result<Contents, Refused> {
        Contents::with(USUAL, &[])
    }
    fn new(Contents(bytes): Contents) -> Result<Self, Refused> {
        if !(LEAST..=MOST).contains(&bytes.len()) {
            return Err(Refused::new(format!("spapr-nvram must be between {LEAST} and {MOST} bytes in size")));
        }
        let mut buf = Buffer::new(bytes.len());
        if let Some(b) = buf.piece(0, bytes.len()) {
            b.copy_from_slice(&bytes);
        }
        Ok(SpaprNvram(SpaprNvramState { buf }))
    }
    fn shape(&self) -> Shape {
        let area = Area::new("spapr-nvram", self.0.buf.as_slice().len() as u64).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned().order(Order::Big);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut SpaprNvramState {
        &mut self.0
    }
    fn check(&self, s: &SpaprNvramState) -> Result<(), Refused> {
        if s.buf.as_slice().len() != self.0.buf.as_slice().len() {
            return Err(Refused::new("it is of an NVRAM of another size"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        let at = place.at as usize;
        self.0.buf.as_slice().get(at..at + size.bytes()).map_or(0, |b| Order::Big.number(b))
    }
    fn write(&mut self, place: Place, size: Size, value: u64, _: &mut Cx) {
        if let Some(b) = self.0.buf.piece(place.at as usize, size.bytes()) {
            Order::Big.bytes(value, b);
        }
    }
}
