// Public: Intel, "82576EB Gigabit Ethernet Controller Datasheet" (320961)
// Spec: docs/engine-specs/igb.md
//! Where the registers of the 82576 are, those that the older ones have not or have in another place.
#[rustfmt::skip]
mod all {
    pub const FCRTC: u32 = 0x2170;
    pub const TCPTIMER: u32 = 0x104c;
    pub const FRTIMER: u32 = 0x1048;
    pub const EEMNGCTL: u32 = 0x1010;
    /// The causes, where this one has them.
    pub const CAUSES: u32 = 0x1500;
    pub const CAUSES_SET: u32 = 0x1504;
    pub const CAUSES_ON: u32 = 0x1508;
    pub const CAUSES_OFF: u32 = 0x150c;
    pub const CAUSES_AUTO: u32 = 0x1510;
    pub const GPIE: u32 = 0x1514;
    pub const EICS: u32 = 0x1520;
    pub const EIMS: u32 = 0x1524;
    pub const EIMC: u32 = 0x1528;
    pub const EIAC: u32 = 0x152c;
    pub const EIAM: u32 = 0x1530;
    pub const EICR: u32 = 0x1580;
    pub const EITR: u32 = 0x1680;
    pub const IVAR: u32 = 0x1700;
    pub const IVAR_MISC: u32 = 0x1740;
    pub const RXPBS: u32 = 0x2404;
    pub const TXPBS: u32 = 0x3404;
    pub const DTXSWC: u32 = 0x3500;
    pub const DTXCTL: u32 = 0x3590;
    pub const VMVIR: u32 = 0x3700;
    pub const VMBMEM: u32 = 0x0800;
    pub const P2VMAILBOX: u32 = 0x0c00;
    pub const V2PMAILBOX: u32 = 0x0c40;
    pub const MBVFICR: u32 = 0x0c80;
    pub const MBVFIMR: u32 = 0x0c84;
    pub const VFLRE: u32 = 0x0c88;
    pub const VFRE: u32 = 0x0c8c;
    pub const VFTE: u32 = 0x0c90;
    pub const RLPML: u32 = 0x5004;
    pub const RFCTL: u32 = 0x5008;
    /// The last 8 addresses.
    pub const RA2: u32 = 0x54e0;
    pub const VT_CTL: u32 = 0x581c;
    pub const MRQC: u32 = 0x5818;
    pub const VMOLR: u32 = 0x5ad0;
    pub const RPLOLR: u32 = 0x5af0;
    pub const SWSM: u32 = 0x5b50;
    pub const SW_FW_SYNC: u32 = 0x5b5c;
    pub const RETA: u32 = 0x5c00;
    pub const RSSRK: u32 = 0x5c80;
    pub const ETQF: u32 = 0x5cb0;
    pub const VLVF: u32 = 0x5d00;
    pub const TSYNCRXCFG: u32 = 0x5f50;
    pub const UTA: u32 = 0xa000;
    pub const SYSTIML: u32 = 0xb600;
    pub const SYSTIMH: u32 = 0xb604;
    pub const TIMINCA: u32 = 0xb608;
    pub const TIMADJL: u32 = 0xb60c;
    pub const TIMADJH: u32 = 0xb610;
    pub const TSYNCTXCTL: u32 = 0xb614;
    pub const TXSTMPL: u32 = 0xb618;
    pub const TXSTMPH: u32 = 0xb61c;
    pub const TSYNCRXCTL: u32 = 0xb620;
    pub const RXSTMPL: u32 = 0xb624;
    pub const RXSTMPH: u32 = 0xb628;
    pub const RXSATRL: u32 = 0xb62c;
    pub const RXSATRH: u32 = 0xb630;
    /// The counters of each machine, 0x100 from those of one to those of the next.
    pub const OF_MACHINES: u32 = 0x10010;

    /// The queues, 0x40 from one to the next, and in each one:
    pub const RECEIVES: u32 = 0xc000;
    pub const SENDS: u32 = 0xe000;
    pub const EACH: u32 = 0x40;
    pub const LEN: u32 = 0x08;
    pub const SRRCTL: u32 = 0x0c;
    pub const HEAD: u32 = 0x10;
    pub const TAIL: u32 = 0x18;
    pub const CONTROL: u32 = 0x28;
    pub const LOST: u32 = 0x30;
    pub const TOLD_AT: u32 = 0x38;
    pub const QUEUE_ON: u32 = 1 << 25;

    pub const CTRL_NO_MASTER: u32 = 1 << 2;
    pub const STATUS_READ: u32 = 1 << 9;
    pub const STATUS_PHY_RESET: u32 = 1 << 10;
    pub const STATUS_MASTER: u32 = 1 << 19;
    pub const STATUS_RESET_DONE: u32 = 1 << 21;
    /// Of `CTRL_EXT`: the driver says that the function is ready; there is a tag outside of the tag; and looking at the causes masks what `CAUSES_AUTO` says.
    pub const READY: u32 = 1 << 14;
    pub const TWO_TAGS: u32 = 1 << 26;
    pub const MASKS_AT_READ: u32 = 1 << 27;
    /// Of `GPIE`.
    pub const KEEPS_CAUSES: u32 = 1;
    pub const SEVERAL: u32 = 1 << 4;

    /// Causes.
    pub const MAILBOX: u32 = 1 << 8;
    pub const ASSERTED: u32 = 1 << 31;

    /// Of `RXCSUM`.
    pub const LOOKS_IP: u32 = 1 << 8;
    pub const LOOKS_CARRIED: u32 = 1 << 9;
    pub const LOOKS_SCTP: u32 = 1 << 11;
    pub const HASH_AND_NOT_SUM: u32 = 1 << 13;

    /// Of the mailbox, as the virtual function sees it.
    pub const ASKS: u32 = 1;
    pub const ANSWERS: u32 = 2;
    pub const ITS: u32 = 4;
    pub const OURS: u32 = 8;
    pub const PF_SAID: u32 = 1 << 4;
    pub const PF_ANSWERED: u32 = 1 << 5;
    pub const PF_RESETS: u32 = 1 << 6;
    pub const PF_DID: u32 = 1 << 7;
    /// And of the other side: it takes the buffer away from the virtual one.
    pub const TAKES: u32 = 1 << 4;

    /// Of `VMOLR`, and of `RPLOLR` the first two of these.
    pub const CUTS_CRC: u32 = 1 << 31;
    pub const CUTS_TAG: u32 = 1 << 30;
    pub const ALL_GROUPS: u32 = 1 << 28;
    pub const EVERYONE: u32 = 1 << 27;
    pub const ONE_OF_TABLE: u32 = 1 << 26;
    pub const GROUP_OF_TABLE: u32 = 1 << 25;
    pub const WITHOUT_TAG: u32 = 1 << 24;
    pub const SPREADS: u32 = 1 << 17;
    pub const LONG: u32 = 1 << 16;
    /// Of `VT_CTL`.
    pub const COPIES: u32 = 1 << 30;
    pub const NO_DEFAULT: u32 = 1 << 29;
}
pub use all::*;
use crate::intel::regs::*;

/// The place of a register that answers also in another one.
pub fn known(at: u32) -> u32 {
    match at {
        CTRL_DUP => CTRL,
        // The first four queues, where the older ones have them.
        0x2800..0x2c00 if at & 0xc0 == 0 => RECEIVES + (at >> 8 & 3) * EACH + (at & 0x3f),
        0x3800..0x3c00 if at & 0xc0 == 0 => SENDS + (at >> 8 & 3) * EACH + (at & 0x3f),
        ICR => CAUSES,
        ICS => CAUSES_SET,
        IMS => CAUSES_ON,
        IMC => CAUSES_OFF,
        0x00e0 => CAUSES_AUTO,
        0x0040..=0x00bc => at - 0x40 + RA,
        0x0200..=0x03fc => at - 0x200 + MTA,
        0x0600..=0x07fc => at - 0x600 + VFTA,
        _ => at,
    }
}

/// The bits that a guest can write in a register that does nothing more. 0 for one that is not there.
pub fn plain(at: u32) -> u32 {
    match at {
        RECEIVES..0xc400 => match at & 0x3f {
            LEN => 0xf_fff0,
            HEAD | TAIL => 0xffff,
            0x00 => !0xf,
            0x04 | SRRCTL | 0x14 | CONTROL => !0,
            LOST => 0xfff,
            _ => 0,
        },
        SENDS..0xe400 => match at & 0x3f {
            LEN => 0xf_fff0,
            HEAD | TAIL => 0xffff,
            0x00 => !0xf,
            0x04 | 0x14 | CONTROL | TOLD_AT | 0x3c => !0,
            _ => 0,
        },
        CTRL_EXT | FCAL | FCAH | FCT | VET | FCTTV | 0x0034 | 0x0e14 | LEDCTL | 0x5b00 => !0,
        RCTL | TCTL | 0x0404 | TIPG | FCRTL | FCRTH | FCRTC => !0,
        CAUSES_AUTO | EIAC | EIAM | GPIE | TCPTIMER => !0,
        IVAR..=0x171c | IVAR_MISC => !0,
        RXPBS | TXPBS => 0x7f,
        0x2408 => 0xffff,
        DTXSWC | DTXCTL | VMVIR..=0x371c | MBVFIMR | VFRE | VFTE => !0,
        VMBMEM..=0x09fc => !0,
        RXCSUM | RLPML | RFCTL => !0,
        MTA..=0x53fc | RA..=0x551c | VFTA..=0x57fc | 0x55fc => !0,
        WUC | WUFC | WUS | IPAV | MANC | MRQC | VT_CTL => !0,
        IP4AT..=0x585c | IP6AT..=0x58ac | WUPL | WUPM..=0x5a7c | 0x59e0..=0x59fc | 0x5a80..=0x5aa0 => !0,
        VMOLR..=0x5aec | RPLOLR => !0,
        SW_FW_SYNC | 0x5b54 => !0,
        RETA..=0x5ca4 | ETQF..=0x5ccc | VLVF..=0x5d7c | TSYNCRXCFG => !0,
        FFLT..=0x5f38 | FFMT..=0x93fc | FFVT..=0x9bfc => !0,
        UTA..=0xa1fc => !0,
        TIMINCA | TIMADJL => !0,
        TSYNCTXCTL | TSYNCRXCTL => !1,
        _ => 0,
    }
}

/// What the machine `n` sees at each of its registers: one of the real ones. The rest of them do more, or are not there.
pub fn of_machine(at: u32, n: u32) -> Option<u32> {
    let queue = |place: u32| match at {
        _ if place >= 0x400 => None,
        // Its two queues, in the old places and in the new ones.
        _ if at < 0xc000 => (place & 0xc0 == 0 && place >> 8 < 2).then_some((place >> 8, place & 0x3f)),
        _ => (place / EACH < 2).then_some((place / EACH, place % EACH)),
    };
    let at = match at {
        VMBMEM..=0x083c => at + 0x40 * n,
        0x0f0c => PSRTYPE + 4 * n,
        // One of them is in another place there.
        0x0f3c => OF_MACHINES + 0x100 * n + 0x28,
        0x0f10 | 0x0f14 | 0x0f18 | 0x0f34 | 0x0f40 | 0x0f44 | 0x0f48 | 0x0f50 => OF_MACHINES + 0x100 * n + at - 0x0f10,
        0x2800..0x2c00 | RECEIVES..0xc400 => {
            let (q, rest) = queue(at - if at < 0xc000 { 0x2800 } else { RECEIVES })?;
            RECEIVES + (n + 8 * q) * EACH + rest
        }
        0x3800..0x3c00 | SENDS..0xe400 => {
            let (q, rest) = queue(at - if at < 0xc000 { 0x3800 } else { SENDS })?;
            SENDS + (n + 8 * q) * EACH + rest
        }
        _ => return None,
    };
    Some(at)
}
pub const PSRTYPE: u32 = 0x5480;
