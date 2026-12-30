// From: keycodemapdb, data/keymaps.csv
// Public: USB HID Usage Tables 1.4; keysymdef.h of X.Org
//
// Taken under its BSD licence, on 2026-12-30.
//
// Copyright (c) Individual contributors.
// All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
//     1. Redistributions of source code must retain the above copyright notice,
//        this list of conditions and the following disclaimer.
//
//     2. Redistributions in binary form must reproduce the above copyright
//        notice, this list of conditions and the following disclaimer in the
//        documentation and/or other materials provided with the distribution.
//
//     3. Neither the name of the copyright holder nor the names of its contributors
//        may be used to endorse or promote products derived from this software
//        without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
// ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
// WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
// ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
// (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
// LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
// ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
// SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
//! The numbers that a key has: the name that the orders give it, that of a PC (its code of the set 1, with 0x80 more if it comes after e0), and that of USB, by which the machine is told. And which key gives each symbol of X
//! in a keyboard of the United States.

/// A key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key {
    pub name: &'static str,
    pub number: u8,
    /// Its page times 65536 and its place in it, or 0 if USB has none.
    pub usage: u32,
}

const fn key(name: &'static str, number: u8, usage: u32) -> Key {
    Key { name, number, usage }
}

/// Where two have the same number, the first one is the one that it means.
pub const KEYS: &[Key] = &[
    key("shift", 0x2a, 0x700e1), key("shift_r", 0x36, 0x700e5), key("alt", 0x38, 0x700e2), key("alt_r", 0xb8, 0x700e6), key("ctrl", 0x1d, 0x700e0), key("ctrl_r", 0x9d, 0x700e4),
    key("menu", 0x9e, 0x70076), key("esc", 0x01, 0x70029), key("1", 0x02, 0x7001e), key("2", 0x03, 0x7001f), key("3", 0x04, 0x70020), key("4", 0x05, 0x70021), key("5", 0x06, 0x70022),
    key("6", 0x07, 0x70023), key("7", 0x08, 0x70024), key("8", 0x09, 0x70025), key("9", 0x0a, 0x70026), key("0", 0x0b, 0x70027), key("minus", 0x0c, 0x7002d), key("equal", 0x0d, 0x7002e),
    key("backspace", 0x0e, 0x7002a), key("tab", 0x0f, 0x7002b), key("q", 0x10, 0x70014), key("w", 0x11, 0x7001a), key("e", 0x12, 0x70008), key("r", 0x13, 0x70015), key("t", 0x14, 0x70017),
    key("y", 0x15, 0x7001c), key("u", 0x16, 0x70018), key("i", 0x17, 0x7000c), key("o", 0x18, 0x70012), key("p", 0x19, 0x70013), key("bracket_left", 0x1a, 0x7002f),
    key("bracket_right", 0x1b, 0x70030), key("ret", 0x1c, 0x70028), key("a", 0x1e, 0x70004), key("s", 0x1f, 0x70016), key("d", 0x20, 0x70007), key("f", 0x21, 0x70009),
    key("g", 0x22, 0x7000a), key("h", 0x23, 0x7000b), key("j", 0x24, 0x7000d), key("k", 0x25, 0x7000e), key("l", 0x26, 0x7000f), key("semicolon", 0x27, 0x70033),
    key("apostrophe", 0x28, 0x70034), key("grave_accent", 0x29, 0x70035), key("backslash", 0x2b, 0x70031), key("z", 0x2c, 0x7001d), key("x", 0x2d, 0x7001b), key("c", 0x2e, 0x70006),
    key("v", 0x2f, 0x70019), key("b", 0x30, 0x70005), key("n", 0x31, 0x70011), key("m", 0x32, 0x70010), key("comma", 0x33, 0x70036), key("dot", 0x34, 0x70037), key("slash", 0x35, 0x70038),
    key("spc", 0x39, 0x7002c), key("caps_lock", 0x3a, 0x70039), key("f1", 0x3b, 0x7003a), key("f2", 0x3c, 0x7003b), key("f3", 0x3d, 0x7003c), key("f4", 0x3e, 0x7003d),
    key("f5", 0x3f, 0x7003e), key("f6", 0x40, 0x7003f), key("f7", 0x41, 0x70040), key("f8", 0x42, 0x70041), key("f9", 0x43, 0x70042), key("f10", 0x44, 0x70043),
    key("num_lock", 0x45, 0x70053), key("scroll_lock", 0x46, 0x70047), key("kp_divide", 0xb5, 0x70054), key("kp_multiply", 0x37, 0x70055), key("kp_subtract", 0x4a, 0x70056),
    key("kp_add", 0x4e, 0x70057), key("kp_enter", 0x9c, 0x70058), key("kp_decimal", 0x53, 0x70063), key("kp_0", 0x52, 0x70062), key("kp_1", 0x4f, 0x70059), key("kp_2", 0x50, 0x7005a),
    key("kp_3", 0x51, 0x7005b), key("kp_4", 0x4b, 0x7005c), key("kp_5", 0x4c, 0x7005d), key("kp_6", 0x4d, 0x7005e), key("kp_7", 0x47, 0x7005f), key("kp_8", 0x48, 0x70060),
    key("kp_9", 0x49, 0x70061), key("less", 0x56, 0x70064), key("f11", 0x57, 0x70044), key("f12", 0x58, 0x70045), key("print", 0xb7, 0x70046), key("home", 0xc7, 0x7004a),
    key("pgup", 0xc9, 0x7004b), key("pgdn", 0xd1, 0x7004e), key("end", 0xcf, 0x7004d), key("left", 0xcb, 0x70050), key("up", 0xc8, 0x70052), key("down", 0xd0, 0x70051),
    key("right", 0xcd, 0x7004f), key("insert", 0xd2, 0x70049), key("delete", 0xd3, 0x7004c), key("stop", 0xe8, 0x70078), key("again", 0x85, 0x70079), key("props", 0x86, 0x700a3),
    key("undo", 0x87, 0x7007a), key("front", 0x8c, 0x70077), key("copy", 0xf8, 0x7007c), key("open", 0x64, 0x70074), key("paste", 0x65, 0x7007d), key("find", 0xc1, 0x7007e),
    key("cut", 0xbc, 0x7007b), key("lf", 0x5b, 0x0), key("help", 0xf5, 0x70075), key("meta_l", 0xdb, 0x700e3), key("meta_r", 0xdc, 0x700e7), key("compose", 0xdd, 0x70065),
    key("pause", 0xc6, 0x70048), key("ro", 0x73, 0x70087), key("hiragana", 0x77, 0x70093), key("henkan", 0x79, 0x7008a), key("yen", 0x7d, 0x70089), key("muhenkan", 0x7b, 0x7008b),
    key("katakanahiragana", 0x70, 0x70088), key("kp_comma", 0x7e, 0x70085), key("kp_equals", 0x59, 0x70067), key("power", 0xde, 0x70066), key("sleep", 0xdf, 0x10082),
    key("wake", 0xe3, 0x10083), key("audionext", 0x99, 0xc00b5), key("audioprev", 0x90, 0xc00b6), key("audiostop", 0xa4, 0xc00b7), key("audioplay", 0xa2, 0xc00cd),
    key("audiomute", 0xa0, 0xc00e2), key("volumeup", 0xb0, 0xc00e9), key("volumedown", 0xae, 0xc00ea), key("mediaselect", 0xed, 0xc0183), key("mail", 0xec, 0xc018a),
    key("calculator", 0xa1, 0xc0192), key("computer", 0xeb, 0xc0194), key("ac_home", 0xb2, 0xc0223), key("ac_back", 0xea, 0xc0224), key("ac_forward", 0xe9, 0xc0225),
    key("ac_refresh", 0xe7, 0xc0227), key("ac_bookmarks", 0xe6, 0xc022a), key("lang1", 0xf2, 0x70090), key("lang2", 0xf1, 0x70091), key("f13", 0x5d, 0x70068), key("f14", 0x5e, 0x70069),
    key("f15", 0x5f, 0x7006a), key("f16", 0x55, 0x7006b), key("f17", 0x83, 0x7006c), key("f18", 0xf7, 0x7006d), key("f19", 0x84, 0x7006e), key("f20", 0x5a, 0x7006f),
    key("f21", 0x74, 0x70070), key("f22", 0xf9, 0x70071), key("f23", 0x6d, 0x70072), key("f24", 0x6f, 0x70073), key("asterisk", 0x37, 0x70055), key("sysrq", 0x54, 0x70046),
];

/// By their number, in order.
const SYMBOLS: &[(u32, &str)] = &[
    (0x20, "spc"), (0x21, "1"), (0x22, "apostrophe"), (0x23, "3"), (0x24, "4"), (0x25, "5"), (0x26, "7"), (0x27, "apostrophe"), (0x28, "9"), (0x29, "0"), (0x2a, "8"), (0x2b, "equal"),
    (0x2c, "comma"), (0x2d, "minus"), (0x2e, "dot"), (0x2f, "slash"), (0x30, "0"), (0x31, "1"), (0x32, "2"), (0x33, "3"), (0x34, "4"), (0x35, "5"), (0x36, "6"), (0x37, "7"), (0x38, "8"),
    (0x39, "9"), (0x3a, "semicolon"), (0x3b, "semicolon"), (0x3c, "comma"), (0x3d, "equal"), (0x3e, "dot"), (0x3f, "slash"), (0x40, "2"), (0x41, "a"), (0x42, "b"), (0x43, "c"), (0x44, "d"),
    (0x45, "e"), (0x46, "f"), (0x47, "g"), (0x48, "h"), (0x49, "i"), (0x4a, "j"), (0x4b, "k"), (0x4c, "l"), (0x4d, "m"), (0x4e, "n"), (0x4f, "o"), (0x50, "p"), (0x51, "q"), (0x52, "r"),
    (0x53, "s"), (0x54, "t"), (0x55, "u"), (0x56, "v"), (0x57, "w"), (0x58, "x"), (0x59, "y"), (0x5a, "z"), (0x5b, "bracket_left"), (0x5c, "backslash"), (0x5d, "bracket_right"), (0x5e, "6"),
    (0x5f, "minus"), (0x60, "grave_accent"), (0x61, "a"), (0x62, "b"), (0x63, "c"), (0x64, "d"), (0x65, "e"), (0x66, "f"), (0x67, "g"), (0x68, "h"), (0x69, "i"), (0x6a, "j"), (0x6b, "k"),
    (0x6c, "l"), (0x6d, "m"), (0x6e, "n"), (0x6f, "o"), (0x70, "p"), (0x71, "q"), (0x72, "r"), (0x73, "s"), (0x74, "t"), (0x75, "u"), (0x76, "v"), (0x77, "w"), (0x78, "x"), (0x79, "y"),
    (0x7a, "z"), (0x7b, "bracket_left"), (0x7c, "backslash"), (0x7d, "bracket_right"), (0x7e, "grave_accent"), (0xfe03, "alt_r"), (0xfe20, "tab"), (0xff08, "backspace"), (0xff09, "tab"),
    (0xff0a, "ret"), (0xff0d, "ret"), (0xff13, "pause"), (0xff14, "scroll_lock"), (0xff15, "print"), (0xff1b, "esc"), (0xff22, "muhenkan"), (0xff23, "henkan"), (0xff25, "hiragana"),
    (0xff27, "katakanahiragana"), (0xff31, "lang1"), (0xff34, "lang2"), (0xff50, "home"), (0xff51, "left"), (0xff52, "up"), (0xff53, "right"), (0xff54, "down"), (0xff55, "pgup"),
    (0xff56, "pgdn"), (0xff57, "end"), (0xff61, "print"), (0xff62, "print"), (0xff63, "insert"), (0xff67, "compose"), (0xff6a, "help"), (0xff6b, "pause"), (0xff7e, "alt_r"),
    (0xff7f, "num_lock"), (0xff80, "spc"), (0xff89, "tab"), (0xff8d, "kp_enter"), (0xff95, "kp_7"), (0xff96, "kp_4"), (0xff97, "kp_8"), (0xff98, "kp_6"), (0xff99, "kp_2"), (0xff9a, "kp_9"),
    (0xff9b, "kp_3"), (0xff9c, "kp_1"), (0xff9d, "kp_5"), (0xff9e, "kp_0"), (0xff9f, "kp_decimal"), (0xffaa, "kp_multiply"), (0xffab, "kp_add"), (0xffac, "kp_decimal"),
    (0xffad, "kp_subtract"), (0xffae, "kp_decimal"), (0xffaf, "kp_divide"), (0xffb0, "kp_0"), (0xffb1, "kp_1"), (0xffb2, "kp_2"), (0xffb3, "kp_3"), (0xffb4, "kp_4"), (0xffb5, "kp_5"),
    (0xffb6, "kp_6"), (0xffb7, "kp_7"), (0xffb8, "kp_8"), (0xffb9, "kp_9"), (0xffbd, "kp_equals"), (0xffbe, "f1"), (0xffbf, "f2"), (0xffc0, "f3"), (0xffc1, "f4"), (0xffc2, "f5"),
    (0xffc3, "f6"), (0xffc4, "f7"), (0xffc5, "f8"), (0xffc6, "f9"), (0xffc7, "f10"), (0xffc8, "f11"), (0xffc9, "f12"), (0xffca, "f13"), (0xffcb, "f14"), (0xffcc, "f15"), (0xffcd, "f16"),
    (0xffce, "f17"), (0xffcf, "f18"), (0xffd0, "f19"), (0xffd1, "f20"), (0xffd2, "f21"), (0xffd3, "f22"), (0xffd4, "f23"), (0xffd5, "f24"), (0xffe1, "shift"), (0xffe2, "shift_r"),
    (0xffe3, "ctrl"), (0xffe4, "ctrl_r"), (0xffe5, "caps_lock"), (0xffe7, "meta_l"), (0xffe8, "meta_r"), (0xffe9, "alt"), (0xffea, "alt_r"), (0xffeb, "meta_l"), (0xffec, "meta_r"),
    (0xffff, "delete"),
];

pub fn by_name(name: &str) -> Option<Key> {
    KEYS.iter().copied().find(|k| k.name == name)
}
/// By that of a PC. The codes that begin with e0 come with it too.
pub fn by_number(number: u32) -> Option<Key> {
    let short = match number {
        0xe000..=0xe07f => number & 0x7f | 0x80,
        n => n,
    };
    KEYS.iter().copied().find(|k| u32::from(k.number) == short)
}
/// The key that has that symbol, alone or with others.
pub fn by_symbol(symbol: u32) -> Option<Key> {
    // Those of Unicode that are also of Latin 1.
    let symbol = if (0x100_0020..0x100_0100).contains(&symbol) { symbol - 0x100_0000 } else { symbol };
    by_name(SYMBOLS.binary_search_by_key(&symbol, |s| s.0).ok().map(|n| SYMBOLS[n].1)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_one_is_found() {
        assert!(SYMBOLS.is_sorted_by(|a, b| a.0 < b.0));
        for (_, name) in SYMBOLS {
            assert!(by_name(name).is_some_and(|k| k.usage != 0), "{name}");
        }
        for k in KEYS {
            let same = by_number(k.number.into()).unwrap();
            assert!(same.name == k.name || matches!(k.name, "asterisk"), "{} is {}", k.name, same.name);
            assert_eq!(KEYS.iter().filter(|o| o.name == k.name).count(), 1);
        }
        let is = |k: Option<Key>, name| k.is_some_and(|k| k.name == name);
        assert!(is(by_symbol(0x61), "a") && is(by_symbol(0x41), "a") && is(by_symbol(0x21), "1") && is(by_symbol(0x100_003a), "semicolon") && is(by_symbol(0xff95), "kp_7"));
        assert!(is(by_number(0xe048), "up") && is(by_number(0xc8), "up") && is(by_number(0x54), "sysrq"));
        assert_eq!((by_symbol(0x20ac), by_number(0x1_0001), by_number(0)), (None, None, None));
    }
}
