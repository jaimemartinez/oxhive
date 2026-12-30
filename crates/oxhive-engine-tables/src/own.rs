// Spec: docs/engine-specs/acpi-tables.md
//! Tables of the user (`-acpitable`): they come whole, or without the header, that is put here.

const HEADER: usize = 36;
const MOST: usize = 0xffff;

/// What was asked of one. What is not said is that of the file, or `QEMU` and 1 in what comes without a header.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Own {
    /// The files one after the other.
    pub content: Vec<u8>,
    /// They already have the header (`file`), or they do not (`data`).
    pub whole: bool,
    pub sign: Option<String>,
    pub revision: Option<u8>,
    pub maker: Option<String>,
    pub model: Option<String>,
    pub model_revision: Option<u32>,
    pub compiler: Option<String>,
    pub compiler_revision: Option<u32>,
}
impl Own {
    /// The table as it goes in the list, and what has to be warned of.
    pub fn table(&self) -> Result<(Vec<u8>, Option<String>), String> {
        let len = self.content.len();
        let mut out = Vec::new();
        if !self.whole {
            out.extend(b"QEMU\0\0\0\0\x01\0QEMUQEQEMUQEMU\x01\0\0\0QEMU\x01\0\0\0");
        } else if len < HEADER {
            return Err(format!("ACPI table claiming to have header is too short, available: {len}, expected: {HEADER}"));
        }
        let total = out.len().saturating_add(len);
        if total > MOST {
            return Err(format!("ACPI table too big, requested: {total}, max: {MOST}"));
        }
        out.extend_from_slice(&self.content);
        let said = u32::from_le_bytes([out[4], out[5], out[6], out[7]]);
        let warning = (self.whole && said as usize != total).then(|| format!("ACPI table has wrong length, header says {said}, actual size {total} bytes"));
        let mut put = |at: usize, room: usize, what: Option<&[u8]>| {
            if let Some(what) = what {
                let field = &mut out[at..at + room];
                field.fill(0);
                field.iter_mut().zip(what).for_each(|(to, from)| *to = *from);
            }
        };
        let text = |s: &'_ Option<String>| s.as_ref().map(|s| s.as_bytes().to_vec());
        put(0, 4, text(&self.sign).as_deref());
        put(4, 4, Some(&(total as u32).to_le_bytes()));
        put(8, 1, self.revision.map(|n| [n]).as_ref().map(|n| &n[..]));
        put(9, 1, Some(&[0]));
        put(10, 6, text(&self.maker).as_deref());
        put(16, 8, text(&self.model).as_deref());
        put(24, 4, self.model_revision.map(u32::to_le_bytes).as_ref().map(|n| &n[..]));
        put(28, 4, text(&self.compiler).as_deref());
        put(32, 4, self.compiler_revision.map(u32::to_le_bytes).as_ref().map(|n| &n[..]));
        out[9] = out.iter().fold(0u8, |sum, b| sum.wrapping_sub(*b));
        Ok((out, warning))
    }
}

/// The names that `RSDT` and `FACP` have to have because of a table `SLIC`: Windows compares them.
pub(crate) fn names(all: &[Vec<u8>]) -> Option<([u8; 6], [u8; 8])> {
    let slic = all.iter().find(|t| t.starts_with(b"SLIC"))?;
    Some((slic.get(10..16)?.try_into().ok()?, slic.get(16..24)?.try_into().ok()?))
}

/// The names of all the tables, as `x-oem-id` and `x-oem-table-id` give them.
pub fn maker(name: &str) -> Result<[u8; 6], String> {
    padded(name, "x-oem-id")
}
pub fn model(name: &str) -> Result<[u8; 8], String> {
    padded(name, "x-oem-table-id")
}
fn padded<const N: usize>(name: &str, option: &str) -> Result<[u8; N], String> {
    if name.len() > N {
        return Err(format!("User specified {option} value is bigger than {N} bytes in size"));
    }
    let mut out = [b' '; N];
    out[..name.len()].copy_from_slice(name.as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_be_a_table_is_refused() {
        let own = |whole, len| Own { whole, content: vec![0; len], ..Own::default() }.table();
        assert_eq!(own(true, 35).unwrap_err(), "ACPI table claiming to have header is too short, available: 35, expected: 36");
        assert_eq!(own(false, 0xffff).unwrap_err(), "ACPI table too big, requested: 65571, max: 65535");
        assert_eq!(own(true, 36).unwrap().1.unwrap(), "ACPI table has wrong length, header says 0, actual size 36 bytes");
        let (table, warning) = own(false, 5).unwrap();
        assert!(warning.is_none() && table.len() == 41 && table.iter().fold(0u8, |s, b| s.wrapping_add(*b)) == 0);
        assert!(maker("ABCDEFG").is_err() && maker("AB").unwrap() == *b"AB    ");
    }
}
