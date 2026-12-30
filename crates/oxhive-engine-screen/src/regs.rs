// Public: IBM VGA/XGA Technical Reference Manual, IBM, May 1992
// Public: the display interface of Bochs, as docs/specs/standard-vga.rst of QEMU and the documentation of Bochs have it
//! The numbers of the registers of a VGA, and of those of Bochs that go with them.

/// The ports.
pub mod port {
    pub const CRT_INDEX_MONO: u16 = 0x3b4;
    pub const CRT_MONO: u16 = 0x3b5;
    pub const STATUS_1_MONO: u16 = 0x3ba;
    pub const ATTRIBUTE: u16 = 0x3c0;
    pub const ATTRIBUTE_READ: u16 = 0x3c1;
    pub const MISC: u16 = 0x3c2;
    pub const SEQUENCER_INDEX: u16 = 0x3c4;
    pub const SEQUENCER: u16 = 0x3c5;
    pub const DAC_READ: u16 = 0x3c7;
    pub const DAC_WRITE: u16 = 0x3c8;
    pub const DAC: u16 = 0x3c9;
    pub const FEATURE_READ: u16 = 0x3ca;
    pub const MISC_READ: u16 = 0x3cc;
    pub const GRAPHICS_INDEX: u16 = 0x3ce;
    pub const GRAPHICS: u16 = 0x3cf;
    pub const CRT_INDEX: u16 = 0x3d4;
    pub const CRT: u16 = 0x3d5;
    pub const STATUS_1: u16 = 0x3da;

    /// In the miscellaneous output: the ports are those of a colour screen.
    pub const COLOUR: u8 = 1;
    /// In the status 1.
    pub const NOT_SEEN: u8 = 1;
    pub const RETRACE: u8 = 8;
}

pub mod sequencer {
    pub const CLOCK: usize = 1;
    pub const PLANES: usize = 2;
    pub const LETTERS: usize = 3;
    pub const MODE: usize = 4;

    /// In `CLOCK`.
    pub const EIGHT_DOTS: u8 = 1;
    pub const HALF_CLOCK: u8 = 8;
    /// In `MODE`.
    pub const NOT_PAIRS: u8 = 4;
    pub const CHAIN_4: u8 = 8;
}

pub mod graphics {
    pub const SET: usize = 0;
    pub const SETS: usize = 1;
    pub const COMPARE: usize = 2;
    pub const ROTATE: usize = 3;
    pub const READ_PLANE: usize = 4;
    pub const MODE: usize = 5;
    pub const MISC: usize = 6;
    pub const COMPARE_PLANES: usize = 7;
    pub const BITS: usize = 8;

    /// In `MODE`.
    pub const COMPARES: u8 = 8;
    pub const ODD_EVEN: u8 = 0x10;
    /// In `MISC`: it is no text.
    pub const PICTURE: u8 = 1;
    pub const CHAIN_ODD_EVEN: u8 = 2;
}

pub mod attribute {
    /// After the sixteen colours.
    pub const MODE: usize = 0x10;
    pub const OVERSCAN: usize = 0x11;
    pub const PLANES: usize = 0x12;
    pub const PANNING: usize = 0x13;
    pub const COLOUR: usize = 0x14;

    /// In the index: the picture is seen.
    pub const SEEN: u8 = 0x20;
    /// In `MODE`.
    pub const LINES_GO_ON: u8 = 4;
    pub const PANNING_SPLITS: u8 = 0x20;
    pub const COLOUR_54: u8 = 0x80;
}

pub mod crt {
    pub const H_DISPLAY_END: usize = 1;
    pub const V_TOTAL: usize = 6;
    pub const OVERFLOW: usize = 7;
    pub const MAX_SCAN: usize = 9;
    pub const CURSOR_START: usize = 0x0a;
    pub const CURSOR_END: usize = 0x0b;
    pub const START_HIGH: usize = 0x0c;
    pub const START_LOW: usize = 0x0d;
    pub const CURSOR_HIGH: usize = 0x0e;
    pub const CURSOR_LOW: usize = 0x0f;
    pub const V_SYNC_END: usize = 0x11;
    pub const V_DISPLAY_END: usize = 0x12;
    pub const OFFSET: usize = 0x13;
    pub const UNDERLINE: usize = 0x14;
    pub const MODE: usize = 0x17;
    pub const LINE_COMPARE: usize = 0x18;

    /// In `CURSOR_START`.
    pub const NO_CURSOR: u8 = 0x20;
    /// In `V_SYNC_END`: the first eight cannot be written.
    pub const LOCKS: u8 = 0x80;
    /// In `UNDERLINE`.
    pub const DOUBLE_WORDS: u8 = 0x40;
    /// In `MODE`.
    pub const BYTES: u8 = 0x40;
}

/// The display registers of Bochs: an index and a value of 16 bits.
pub mod dispi {
    pub const INDEX_PORT: u16 = 0x1ce;

    pub const ID: usize = 0;
    pub const WIDTH: usize = 1;
    pub const HEIGHT: usize = 2;
    pub const BITS: usize = 3;
    pub const ENABLE: usize = 4;
    pub const BANK: usize = 5;
    pub const LINE_WIDTH: usize = 6;
    pub const LINES: usize = 7;
    pub const X: usize = 8;
    pub const Y: usize = 9;
    /// How much memory there is, in pieces of 64 KiB.
    pub const MEMORY_64K: usize = 10;

    pub const ID0: u16 = 0xb0c0;
    pub const ID5: u16 = 0xb0c5;

    /// In `ENABLE`.
    pub const ON: u16 = 1;
    pub const MOST: u16 = 2;
    pub const WIDE_DAC: u16 = 0x20;
    pub const KEEP: u16 = 0x80;

    pub const MOST_WIDTH: u16 = 16000;
    pub const MOST_HEIGHT: u16 = 12000;
    pub const MOST_BITS: u16 = 32;
}

/// The BAR of registers of a VGA of PCI: what is in it, and where.
pub mod mmio {
    pub const EDID: u64 = 0;
    pub const EDID_SIZE: u64 = 384;
    /// The ports from 0x3c0 to 0x3df.
    pub const PORTS: u64 = 0x400;
    pub const PORTS_FROM: u16 = 0x3c0;
    pub const PORTS_SIZE: u64 = 0x20;
    /// Each display register at twice its index.
    pub const DISPLAY: u64 = 0x500;
    pub const DISPLAY_SIZE: u64 = 22;
    pub const MORE: u64 = 0x600;
    pub const MORE_SIZE: u64 = 8;
    /// In those: how many bytes they are, and the order of the bytes of the picture.
    pub const MORE_ORDER: u64 = 4;
    pub const BIG_FIRST: u32 = 0xbebe_bebe;
    pub const LITTLE_FIRST: u32 = 0x1e1e_1e1e;
}
