// Own
use super::*;

fn setup(model: Model) -> Setup {
    Setup { model, cores: vec![if model.is_8() { 1 } else { 0 }, 5] }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<PnvXscom>(&setup(Model::Power8));
    trial::laws::<PnvXscom>(&setup(Model::Power10));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<PnvXscom>(&setup(Model::Power10), &[include_str!("states/1.hex")]);
}

/// Where a register is seen.
fn seen(model: Model, r: u64) -> u64 {
    if model.is_8() { r << 4 & !0xff | r << 3 & 0x78 } else { r << 3 }
}

#[test]
fn each_chip_says_which_one_it_is() {
    for (_, model) in Model::ALL {
        let x = PnvXscom::new(setup(model)).unwrap();
        for r in [CHIP, 0x18002, 0x1005_0001, model.core(5)] {
            assert_eq!(x.register(seen(model, r)), r, "{model:?}");
        }
        assert_eq!(x.get(CHIP), Some(model.id()));
        assert_eq!((x.get(0x18002), x.get(0x18003)), (Some(0), None));
    }
}

#[test]
fn the_cores_are_in_their_places() {
    for (model, r) in [(Model::Power8, 0x1505_0000), (Model::Power9, 0x2505_0000)] {
        let x = PnvXscom::new(setup(model)).unwrap();
        assert_eq!([x.get(r), x.get(r + 1), x.get(r + 2)], [Some(HEAT[0]), Some(HEAT[1]), None]);
        // There is no core 4.
        assert_eq!(x.get(r - 0x100_0000), None);
    }
    let mut x = PnvXscom::new(setup(Model::Power10)).unwrap();
    // Core 5 is the second one of the second four.
    let five = 0x2102_4000;
    assert_eq!((x.get(five + 0x412), x.get(five + 0x1412), x.get(0x2002_8412)), (Some(0), None, Some(0)));
    assert!(x.put(five + 0x449, 0x0700_0700_0000_0000));
    assert_eq!((x.get(five + 0x412), x.get(five + 0x454)), (Some(0xa0), Some(0xc000_c000_0000_0000)));
    assert!(x.put(five + 0x449, 0x0300_0000_0000_0000));
    assert_eq!((x.get(five + 0x412), x.get(0x2002_8412)), (Some(0x20), Some(0)));
}

#[test]
fn a_chip_that_cannot_be_is_refused() {
    for cores in [vec![56], vec![0; 57]] {
        assert!(PnvXscom::new(Setup { model: Model::Power9, cores }).is_err());
    }
}
