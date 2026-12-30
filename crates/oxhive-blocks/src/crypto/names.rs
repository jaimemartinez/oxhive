// Public: RFC 8017 (RSA), ITU-T X.509 (the older name of RSA), RFC 9881 (ML-DSA), RFC 9935 (ML-KEM)
//! The kinds of key that are known by name, for AWS-LC, in place of its own table.
//!
//! That one has a thousand names, each with three addresses that every program writes when it starts, also if it never opens a connection: some 40 KiB for each
//! machine. TLS only asks for the eight that are here; the rest of the keys that it takes the library knows without the table. What is not here is refused
//! as a key that is not known.

use aws_lc_sys as lc;

const KNOWN: [(&[u8], i32); 8] = [
    (&[0x55, 0x08, 0x01, 0x01], lc::NID_rsa),
    (&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x07], lc::NID_rsaesOaep),
    (&[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x11], lc::NID_MLDSA44),
    (&[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x12], lc::NID_MLDSA65),
    (&[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x13], lc::NID_MLDSA87),
    (&[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x04, 0x01], lc::NID_MLKEM512),
    (&[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x04, 0x02], lc::NID_MLKEM768),
    (&[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x04, 0x03], lc::NID_MLKEM1024),
];

/// `name`: as it is in a certificate, without its kind and length.
fn number(name: &[u8]) -> i32 {
    KNOWN.iter().find(|k| k.0 == name).map_or(lc::NID_undef, |k| k.1)
}

/// Whoever calls those of the library gets these, if the program was linked with `--wrap` and their names: build.rs says it for the programs of this crate, and
/// another one that wants it says the same. Nobody asks then for the table, and the linker leaves it out. Without that, and in the tests, all is as always.
#[cfg(target_os = "linux")]
mod instead {
    use super::lc;
    use std::ffi::{c_char, c_int};

    // SAFETY: the name is only for the linker, which puts it in the place of a function of the library with these same types.
    #[unsafe(export_name = "__wrap_aws_lc_0_48_0_OBJ_cbs2nid")]
    unsafe extern "C" fn of_bytes(name: *const lc::CBS) -> c_int {
        // SAFETY: the library gives one of its own, whose bytes are there while this runs.
        let name = unsafe { &*name };
        if name.data.is_null() || name.len == 0 {
            return lc::NID_undef;
        }
        // SAFETY: the same.
        super::number(unsafe { std::slice::from_raw_parts(name.data, name.len) })
    }

    /// Of a curve, by its text. Only `EVP_PKEY_CTX_ctrl_str` asks, which nobody here calls.
    // SAFETY: as the first. It looks at nothing.
    #[unsafe(export_name = "__wrap_aws_lc_0_48_0_OBJ_sn2nid")]
    extern "C" fn of_short(_: *const c_char) -> c_int {
        lc::NID_undef
    }

    // SAFETY: the same.
    #[unsafe(export_name = "__wrap_aws_lc_0_48_0_OBJ_ln2nid")]
    extern "C" fn of_long(_: *const c_char) -> c_int {
        lc::NID_undef
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys that the library knows without the table: Diffie-Hellman, DSA, elliptic curves, RSA, RSA-PSS, Ed25519 and X25519.
    const WITHOUT: [&[u8]; 7] = [
        &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x03, 0x01],
        &[0x2a, 0x86, 0x48, 0xce, 0x38, 0x04, 0x01],
        &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01],
        &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01],
        &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0a],
        &[0x2b, 0x65, 0x70],
        &[0x2b, 0x65, 0x6e],
    ];

    /// Whether the library, with its table, refuses a key of that name because it does not know its kind.
    fn is_unknown(name: &[u8]) -> bool {
        let part = |kind: u8, b: &[u8]| [&[kind, u8::try_from(b.len()).unwrap()], b].concat();
        let key = part(0x30, &[part(0x30, &part(6, name)), part(3, &[0, 0])].concat());
        let mut b = lc::CBS { data: key.as_ptr(), len: key.len() };
        // SAFETY: `b` is of bytes that are there until the end, and what is made of them is given back.
        unsafe {
            lc::ERR_clear_error();
            let made = lc::EVP_parse_public_key(&mut b);
            if !made.is_null() {
                lc::EVP_PKEY_free(made);
                return false;
            }
            // The reason is in the lowest 12 bits.
            let why = (lc::ERR_get_error() & 0xfff) as i32;
            lc::ERR_clear_error();
            why == lc::EVP_R_UNSUPPORTED_ALGORITHM
        }
    }

    /// All the names that the library has: either ours gives the same number, or it makes no difference to any key.
    #[test]
    fn no_kind_of_key_is_missing() {
        let (mut names, mut known) = (0, 0);
        for n in 1..3000 {
            // SAFETY: the object is of the library, and stays there; for a number that is of nobody it gives none.
            let name = unsafe {
                let object = lc::OBJ_nid2obj(n);
                if object.is_null() || lc::OBJ_length(object) == 0 {
                    lc::ERR_clear_error();
                    continue;
                }
                std::slice::from_raw_parts(lc::OBJ_get0_data(object), lc::OBJ_length(object))
            };
            names += 1;
            // SAFETY: it only reads `name`.
            let theirs = unsafe { lc::OBJ_cbs2nid(&lc::CBS { data: name.as_ptr(), len: name.len() }) };
            let ours = number(name);
            if ours != lc::NID_undef {
                known += 1;
                assert_eq!(ours, theirs, "{name:02x?}");
                assert!(!is_unknown(name), "{name:02x?} is not needed");
            } else {
                assert!(WITHOUT.contains(&name) || is_unknown(name), "{name:02x?}, number {n}, is missing");
            }
        }
        assert_eq!(known, KNOWN.len());
        assert!(names > 800, "{names}");
        assert_eq!(number(&[]), lc::NID_undef);
    }

    /// Cut, lengthened and changed: the same number as the library, or none.
    #[test]
    fn it_only_refuses_more() {
        // SAFETY: it only reads `name`.
        let theirs = |name: &[u8]| unsafe { lc::OBJ_cbs2nid(&lc::CBS { data: name.as_ptr(), len: name.len() }) };
        let mut tried = 0;
        let mut look = |name: &[u8]| {
            let ours = number(name);
            assert!(ours == lc::NID_undef || ours == theirs(name), "{name:02x?}: {ours}");
            assert_eq!(ours != lc::NID_undef, KNOWN.iter().any(|k| k.0 == name), "{name:02x?}");
            tried += 1;
        };
        for name in KNOWN.iter().map(|k| k.0).chain(WITHOUT) {
            for end in 0..=name.len() {
                look(&name[..end]);
                look(&name[end..]);
                for more in [0, 1, 0x7f, 0x80, 0xff] {
                    look(&[&name[..end], &[more], &name[end..]].concat());
                }
            }
            for at in 0..name.len() {
                for new in 0..=255 {
                    let mut b = name.to_vec();
                    b[at] = new;
                    look(&b);
                }
            }
            look(&name.repeat(2));
            look(&[name, &[0; 1000]].concat());
        }
        assert!(tried > 20_000);
    }
}
