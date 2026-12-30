// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volume 2
//! The x87. In a node with x86 its numbers are in the node's own: no code of ours uses them, so nothing has to be saved. Only the addresses are changed.
use crate::{Done, Reader, Rm, helpers};
use oxhive_engine_translate::ir::*;

impl Reader<'_> {
    pub(crate) fn x87(&mut self, op: u8) -> Done {
        let at = self.at;
        let (reg, rm) = self.modrm(0)?;
        let reg = reg & 7;
        let whole = self.code_at(at);
        let raw = |m, rm, flags| Op::Raw { op: [0, 0, op], len: 1, wide: false, reg, m, rm, flags };
        match rm {
            Rm::M(m) => {
                if matches!((op, reg), (0xd9, 1) | (0xdb, 4 | 6)) {
                    return self.unknown();
                }
                let m = self.seg(m);
                self.b.put(raw(Some(m), 0, Fl::Keep));
            }
            Rm::R(_) => {
                let r = whole & 7;
                match (op, reg) {
                    // fnstsw ax
                    (0xdf, 4) if r == 0 => {
                        let v = self.b.call(helpers::fnstsw, [ZERO; 3], false, false);
                        self.set(B2, 0, v, false);
                    }
                    // fucomi, fcomi and those that also take one out.
                    (0xdb | 0xdf, 5 | 6) => self.b.put(raw(None, r, Fl::Set)),
                    // fcmov
                    (0xda | 0xdb, 0..=3) => self.b.put(raw(None, r, Fl::Part)),
                    (0xda, 5) if r == 1 => self.b.put(raw(None, r, Fl::Keep)),
                    (0xda, 4..=7) | (0xdb, 7) | (0xdf, 7) => return self.unknown(),
                    _ => self.b.put(raw(None, r, Fl::Keep)),
                }
            }
        }
        Some(false)
    }
}
