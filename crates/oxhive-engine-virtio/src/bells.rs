// Spec: docs/engine-specs/virtio-common.md
//! Where a guest says that there is something in a queue, for whoever can hear it without the processor coming out. It is as good to write there as to say it by the line `bell` of that queue.
use crate::{mmio, pci};
use oxhive_engine_base::{Shape, Size};

/// Which area and where in it, what is written (anything, if there is none), and the line.
pub type Bell = (u16, u64, Option<(Size, u64)>, u16);

/// Those of a device, by what it says of itself. None if it is not of VirtIO.
pub fn bells(shape: &Shape) -> Vec<Bell> {
    let queues = shape.lines_in.iter().find(|l| l.name == "bell").map_or(0..0, |l| l.first..l.first.saturating_add(l.count));
    let mut all = Vec::new();
    for (n, area) in (0u16..).zip(&shape.areas) {
        for q in queues.clone() {
            let value = u64::from(q);
            match area.name {
                mmio::AREA => all.push((n, mmio::reg::RING, Some((Size::Four, value)), q)),
                pci::OLD => all.push((n, pci::OLD_BELL, Some((Size::Two, value)), q)),
                pci::NOTIFY => all.push((n, value * pci::apart(area.size), None, q)),
                _ => {}
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use crate::testing::{WAYS, Way, bell_of, made, made_pci};
    use crate::{Mmio, VirtioPci, blk};
    use oxhive_engine_base::{Device, Place, Shape, Size};
    use oxhive_engine_pci::Pci;

    fn shape(way: Way, page_per_queue: bool) -> Shape {
        let device = blk::Setup { queues: 3, ..Default::default() };
        if way.pci() {
            let (seat, mut setup) = made_pci(way, device);
            setup.page_per_queue = page_per_queue;
            <Pci<VirtioPci<blk::Blk, 1>> as Device>::new((seat, setup)).unwrap().shape()
        } else {
            <Mmio<blk::Blk> as Device>::new(made::<blk::Blk>(way, device)).unwrap().shape()
        }
    }

    #[test]
    fn each_queue_has_its_bells() {
        for way in WAYS {
            let shape = shape(way, false);
            let all = super::bells(&shape);
            // In a PCI bus this one has both interfaces.
            assert_eq!(all.len(), if way.pci() { 6 } else { 3 });
            for q in 0..3 {
                // Where a driver of that way writes, and what.
                let (name, Place { at, .. }, size) = bell_of(way, q);
                let there = all.iter().find(|b| b.3 == q && shape.areas[usize::from(b.0)].name == name).unwrap();
                assert_eq!(there.1, at, "{way:?}");
                assert!(there.2.is_none_or(|v| v == (size, u64::from(q))), "{way:?}");
            }
        }
        let own_page = super::bells(&shape(Way::NewPci, true));
        assert!(own_page.contains(&(own_page.iter().find(|b| b.2.is_none()).unwrap().0, 2 * 4096, None, 2)));
        assert_eq!(own_page.iter().filter(|b| b.2 == Some((Size::Two, 2))).count(), 1);
        assert!(super::bells(&Shape::default()).is_empty());
    }
}
