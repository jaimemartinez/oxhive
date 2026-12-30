// Spec: docs/engine-specs/virtio-9p.md
// Public: 9P2000, section 5 of the manual of Plan 9; the protocol 9P2000.L, documents of diod
//! The bytes of the messages: numbers with the lowest byte first, and texts with their length before.

/// A message that says more than it has, or that has no room for its answer. Whoever sends it does not speak this protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

/// What is left to read of a message, that nobody changes any more.
#[derive(Clone, Copy, Debug)]
pub struct Taking<'a>(pub &'a [u8]);

impl<'a> Taking<'a> {
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], Broken> {
        let (now, rest) = self.0.split_at_checked(n).ok_or(Broken)?;
        self.0 = rest;
        Ok(now)
    }
    fn number<const N: usize>(&mut self) -> Result<[u8; N], Broken> {
        let (now, rest) = self.0.split_first_chunk::<N>().ok_or(Broken)?;
        self.0 = rest;
        Ok(*now)
    }
    pub fn u8(&mut self) -> Result<u8, Broken> {
        self.number().map(u8::from_le_bytes)
    }
    pub fn u16(&mut self) -> Result<u16, Broken> {
        self.number().map(u16::from_le_bytes)
    }
    pub fn u32(&mut self) -> Result<u32, Broken> {
        self.number().map(u32::from_le_bytes)
    }
    pub fn u64(&mut self) -> Result<u64, Broken> {
        self.number().map(u64::from_le_bytes)
    }
    pub fn text(&mut self) -> Result<&'a [u8], Broken> {
        let n = self.u16()?;
        self.bytes(n.into())
    }
}

/// What is said in an answer, after its beginning.
#[derive(Debug, Default)]
pub struct Saying(pub Vec<u8>);

impl Saying {
    pub fn u8(mut self, n: u8) -> Self {
        self.0.push(n);
        self
    }
    pub fn u16(mut self, n: u16) -> Self {
        self.0.extend(n.to_le_bytes());
        self
    }
    pub fn u32(mut self, n: u32) -> Self {
        self.0.extend(n.to_le_bytes());
        self
    }
    pub fn u64(mut self, n: u64) -> Self {
        self.0.extend(n.to_le_bytes());
        self
    }
    pub fn bytes(mut self, b: &[u8]) -> Self {
        self.0.extend(b);
        self
    }
    /// What does not fit in its length is left out.
    pub fn text(self, t: &[u8]) -> Self {
        let n = t.len().min(u16::MAX.into());
        self.u16(n as u16).bytes(&t[..n])
    }
}
