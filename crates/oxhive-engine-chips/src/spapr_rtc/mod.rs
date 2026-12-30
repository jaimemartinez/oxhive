// From: hw/ppc/spapr_rtc.c
// Public: Linux on Power Architecture Reference, "RTAS": get-time-of-day, set-time-of-day
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC pSeries Logical Partition (aka sPAPR) hardware System Emulator
//
// RTAS Real Time Clock
//
// Copyright (c) 2010-2011 David Gibson, IBM Corporation.
// Copyright 2014 David Gibson, Red Hat.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The clock of a `pseries` machine: how far the guest has put it from the date. The guest reads it with calls to the firmware, which come here by registers that no guest sees.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<SpaprRtc>();

state! {
    pub struct SpaprRtcState: "spapr/rtc", version 1 {
        /// In nanoseconds; it goes round, as the date does.
        ns_offset: u64,
    }
}

/// Eight bytes: the date of the guest, in nanoseconds since 1970. It can be written.
pub const DATE: u64 = 0;
/// Eight more, that are only read: how far ahead of that of the node it is.
pub const AHEAD: u64 = 8;

pub struct SpaprRtc(SpaprRtcState);

impl Device for SpaprRtc {
    const NAME: &'static str = "spapr-rtc";
    type Setup = ();
    type State = SpaprRtcState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(SpaprRtc(SpaprRtcState { ns_offset: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("spapr-rtc", 16).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight).order(Order::Big)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut SpaprRtcState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    /// It goes on: a guest that starts again finds its date.
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        if place.at == AHEAD { self.0.ns_offset } else { cx.date().0.wrapping_add(self.0.ns_offset) }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.at == AHEAD {
            return;
        }
        self.0.ns_offset = value.wrapping_sub(cx.date().0);
        cx.tell(Tell::Date { ahead: self.0.ns_offset.cast_signed() / 1_000_000_000 });
    }
}

const DAY: u64 = 86400;

/// Year, month from 1, day, hour, minute and second of so many seconds since 1970.
pub fn date(seconds: u64) -> [u32; 6] {
    // From the first of March of the year 0, in turns of 400 years; so the day that comes every four years is the last one.
    let days = seconds / DAY + 719_468;
    let (turn, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let rest = seconds % DAY;
    let month_from_1 = if month < 10 { month + 3 } else { month - 9 };
    let year = turn * 400 + year + u64::from(month_from_1 <= 2);
    [year, month_from_1, day - (153 * month + 2) / 5 + 1, rest / 3600, rest / 60 % 60, rest % 60].map(|n| n as u32)
}

/// The other way. `None` if there is no such date, or this clock does not reach it: from 1970 to 2500.
pub fn seconds([year, month, day, hour, minute, second]: [u32; 6]) -> Option<u64> {
    if !(1970..=2500).contains(&year) || !(1..=12).contains(&month) || day == 0 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let [y, m, d] = [year, month, day].map(u64::from);
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 719_468;
    let all = days * DAY + u64::from(hour) * 3600 + u64::from(minute) * 60 + u64::from(second);
    // A day that the month does not have comes back as one of the next month.
    (date(all)[2] == day).then_some(all)
}
