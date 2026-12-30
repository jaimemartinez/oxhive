// Own
//! Which device has each address, for the controllers whose guest says only that.
use oxhive_engine_base::state;

state! {
    /// Where a device is: the port of the controller, from 0 on, and the way behind it.
    pub struct Place: "usb-place", version 1 {
        address: u8,
        pub port: u8,
        pub route: u32,
    }
}

/// True if a way goes to that one or is behind it.
pub fn is_behind(route: u32, of: u32) -> bool {
    let deep = (0..5).find(|n| of >> (4 * n) == 0).unwrap_or(5);
    route & ((1 << (4 * deep)) - 1) == of
}

/// Whoever has this address now. The last one that took it is the one that counts.
pub fn set(all: &mut Vec<Place>, address: u8, port: u8, route: u32) {
    all.retain(|p| p.address != address && (p.port, p.route) != (port, route));
    all.push(Place { address, port, route });
}
pub fn find(all: &[Place], address: u8) -> Option<(u8, u32)> {
    all.iter().find(|p| p.address == address).map(|p| (p.port, p.route))
}
/// There is nobody there any more, nor behind it.
pub fn lose(all: &mut Vec<Place>, port: u8, route: u32) {
    all.retain(|p| p.port != port || !is_behind(p.route, route));
}
/// An address has 7 bits.
pub const MOST: usize = 128;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_has_an_address() {
        let mut all = vec![];
        set(&mut all, 0, 0, 0);
        set(&mut all, 5, 0, 0);
        set(&mut all, 0, 0, 0x2);
        set(&mut all, 6, 0, 0x12);
        assert_eq!((find(&all, 5), find(&all, 0), find(&all, 6), find(&all, 7)), (Some((0, 0)), Some((0, 2)), Some((0, 0x12)), None));
        lose(&mut all, 0, 2);
        assert_eq!((find(&all, 5), find(&all, 0), find(&all, 6)), (Some((0, 0)), None, None));
        assert!(is_behind(0x12, 0) && is_behind(0x12, 0x12) && !is_behind(0x12, 0x1) && !is_behind(0x12, 0x112));
    }
}
