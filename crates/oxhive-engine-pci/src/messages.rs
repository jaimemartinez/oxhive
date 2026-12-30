// Public: PCI Local Bus Specification 3.0, PCI-SIG, February 2004, 6.8
//! The interrupts that are messages: MSI and MSI-X.
use crate::function::{Cx, Messages};
use crate::regs;

const ENABLE: u16 = 1;
const X_ENABLE: u16 = 0x8000;
const X_HOLD: u16 = 0x4000;

impl Cx<'_, '_> {
    /// How the guest wants to be told now.
    pub fn messages(&self) -> Messages {
        let flags = |at: usize| regs::word(self.config(), at + 2);
        if let Some(m) = self.layout.msix
            && flags(m.at) & X_ENABLE != 0
        {
            return Messages::Msix(m.count.into());
        }
        if let Some(m) = self.layout.msi {
            let f = flags(m.at);
            if f & ENABLE != 0 {
                return Messages::Msi((1 << (f >> 4 & 7)).min(m.count));
            }
        }
        Messages::Pin
    }

    /// Where a message goes now, and with what: `None` if the guest holds it, or has not turned the messages on, or does not let the function be master of the bus.
    pub fn message_to(&self, n: u32) -> Option<(u64, u32)> {
        if !self.may_send() || self.held(n) {
            return None;
        }
        match self.messages() {
            Messages::Pin => None,
            Messages::Msi(count) => {
                let m = self.layout.msi?;
                let data = u32::from(regs::word(self.config(), m.at + if m.wide { 12 } else { 8 }));
                Some((regs::number(self.config(), m.at + 4, if m.wide { 8 } else { 4 }), data & !(count - 1) | (n % count)))
            }
            Messages::Msix(count) => (n < count).then(|| {
                let (table, entry) = (self.s.table.as_slice(), n as usize * 16);
                (regs::number(table, entry, 8), regs::long(table, entry + 8))
            }),
        }
    }

    /// Sends a message. If the guest has it held it waits; if there are no messages it is lost. With fewer messages than the function wants, several of its own go in the same one.
    pub fn message(&mut self, n: u32) {
        if let Some((at, data)) = self.message_to(n) {
            // A message is a write in memory.
            self.base.signal(at, data);
        } else if self.held(n) {
            self.waits(n, true);
        }
    }

    /// Whether the guest holds a message.
    fn held(&self, n: u32) -> bool {
        match (self.messages(), self.layout.msi, self.layout.msix) {
            (Messages::Msi(count), Some(m), _) => m.masks && regs::long(self.config(), m.holds()) >> (n % count) & 1 != 0,
            (Messages::Msix(count), _, Some(m)) => {
                let all = regs::word(self.config(), m.at + 2) & X_HOLD != 0;
                n < count && (all || self.s.table.as_slice().get(n as usize * 16 + 12).is_none_or(|c| c & 1 != 0))
            }
            _ => false,
        }
    }
    fn waits(&mut self, n: u32, yes: bool) {
        match (self.messages(), self.layout.msi) {
            (Messages::Msi(count), Some(m)) if m.masks => {
                let (at, bit) = (m.holds() + 4, 1 << (n % count));
                let now = regs::long(self.config(), at);
                self.set_config(at, &if yes { now | bit } else { now & !bit }.to_le_bytes());
            }
            (Messages::Msix(_), _) => {
                if let Some([b]) = self.s.pending.piece(n as usize / 8, 1) {
                    let bit = 1 << (n % 8);
                    *b = if yes { *b | bit } else { *b & !bit };
                }
            }
            _ => {}
        }
    }
    /// Those that waited and are not held any more go out.
    fn let_go(&mut self) {
        match self.messages() {
            Messages::Pin => {}
            Messages::Msi(count) => {
                let Some(m) = self.layout.msi.filter(|m| m.masks) else { return };
                let ready = regs::long(self.config(), m.holds() + 4) & !regs::long(self.config(), m.holds());
                for n in (0..count).filter(|n| ready >> n & 1 != 0) {
                    self.waits(n, false);
                    self.message(n);
                }
            }
            Messages::Msix(count) => {
                for byte in 0..self.s.pending.as_slice().len() {
                    let waiting = self.s.pending.as_slice()[byte];
                    for n in (0..8).filter(|bit| waiting >> bit & 1 != 0).map(|bit| byte as u32 * 8 + bit) {
                        if n < count && !self.held(n) {
                            self.waits(n, false);
                            self.message(n);
                        }
                    }
                }
            }
        }
    }

    /// The guest wrote in the configuration.
    pub(crate) fn messages_written(&mut self, touches: &impl Fn(usize, usize) -> bool) {
        if let Some(m) = self.layout.msi
            && touches(m.at, 24)
        {
            // No more than there are.
            let flags = regs::word(self.config(), m.at + 2);
            let most = m.count.trailing_zeros() as u16;
            if flags >> 4 & 7 > most {
                self.set_config(m.at + 2, &(flags & !0x70 | most << 4).to_le_bytes());
            }
            self.let_go();
        }
        if let Some(m) = self.layout.msix
            && touches(m.at + 2, 2)
        {
            self.let_go();
        }
    }
    /// The guest wrote in the table, 4 bytes.
    pub(crate) fn table_written(&mut self, at: usize, bytes: &[u8]) {
        if let Some(to) = self.s.table.piece(at, bytes.len()) {
            to.copy_from_slice(bytes);
        }
        let n = (at / 16) as u32;
        let waited = self.s.pending.as_slice().get(n as usize / 8).is_some_and(|b| b >> (n % 8) & 1 != 0);
        if waited && matches!(self.messages(), Messages::Msix(_)) && !self.held(n) {
            self.waits(n, false);
            self.message(n);
        }
    }
}
