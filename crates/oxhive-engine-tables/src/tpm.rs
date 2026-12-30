// Spec: docs/engine-specs/acpi-tables.md
// Public: TCG PC Client Physical Presence Interface 1.30; TCG PC Client Platform Reset Attack Mitigation 1.10
//! The TPM in the DSDT, with the method by which the guest asks the firmware for changes in it.

use crate::aml::*;
use crate::machine::*;

pub(crate) const REGISTERS: u32 = 0xfed4_0000;
/// The memory by which the guest and the firmware speak of the TPM.
const TALK: u64 = 0xfed4_5000;

pub(crate) fn device_of(tpm: Tpm) -> Aml {
    let new = tpm.kind != TpmKind::Old;
    let crb = tpm.kind == TpmKind::Crb;
    let id = name("_UID", int(1));
    let on = name("_STA", int(0xf));
    let used = name("_CRS", resources([memory32(REGISTERS, if crb { 0x1000 } else { 0x5000 }, true)]));
    let order = if crb { [used, on, id] } else { [id, on, used] };
    device(
        "TPM",
        [
            name("_HID", if new { text("MSFT0101") } else { eisa("PNP0C31") }),
            when(new, || name("_STR", text("TPM 2.0 Device"))),
            all(order),
            when(tpm.asks, asking),
        ],
    )
}

fn asking() -> Aml {
    let nothing = nowhere;
    let function = |n: u64, inside: Vec<Aml>| if_(equal(arg(2), int(n)), inside);
    let given = |n: u64| deref(index(arg(3), int(n), nothing()));
    let put = |value: Aml, list: &str, n: u64| store(value, index(path(list), int(n), nothing()));
    // Local 0 is the operation, and local 1 what the firmware lets be done with it.
    let allowed = || all([store(given(0), local(0)), store(call("TPFN", [local(0)]), local(1))]);
    let mark = || and(local(1), int(7), nothing());
    let refused = || if_(equal(mark(), int(0)), [ret(int(1))]);
    let request = |more: Aml| [store(local(0), path("PPRQ")), store(more, path("PPRM"))];
    let revision = |n: u64, inside: Vec<Aml>| if_(equal(arg(1), int(n)), inside);
    let presence = if_(
        equal(arg(0), uuid("3dddfaa6-361b-4eb4-a424-8d10089d1653")),
        [
            function(0, vec![ret(buffer(&[0xff, 1]))]),
            function(1, vec![ret(text("1.3"))]),
            function(2, vec![allowed(), refused(), all(request(int(0))), ret(int(0))]),
            function(
                3,
                vec![
                    revision(1, vec![put(path("PPRQ"), "TPM2", 1), ret(path("TPM2"))]),
                    revision(2, vec![put(path("PPRQ"), "TPM3", 1), put(path("PPRM"), "TPM3", 2), ret(path("TPM3"))]),
                ],
            ),
            function(4, vec![ret(int(2))]),
            function(5, vec![put(path("LPPR"), "TPM3", 1), put(path("PPRP"), "TPM3", 2), ret(path("TPM3"))]),
            function(6, vec![ret(int(3))]),
            function(
                7,
                vec![
                    allowed(),
                    refused(),
                    if_(equal(mark(), int(2)), [ret(int(3))]),
                    revision(1, request(int(0)).into()),
                    revision(2, request(given(1)).into()),
                    ret(int(0)),
                ],
            ),
            function(8, vec![allowed(), ret(mark())]),
            ret(buffer(&[0])),
        ],
    );
    let clearing = if_(
        equal(arg(0), uuid("376054ed-cc13-4675-901c-4756d7f2d45d")),
        [function(0, vec![ret(buffer(&[3]))]), function(1, vec![store(given(0), local(0)), store(local(0), path("MOVV")), ret(int(0))])],
    );
    all([
        region("TPP2", In::Memory, int(TALK + 0x100), int(0x5a)),
        field("TPP2", Wide::Any, false, Others::Kept, &[("PPIN", 8), ("PPIP", 32), ("PPRP", 32), ("PPRQ", 32), ("PPRM", 32), ("LPPR", 32)]),
        region("TPP3", In::Memory, int(TALK + 0x15a), int(1)),
        field("TPP3", Wide::Byte, false, Others::Kept, &[("MOVV", 8)]),
        method(
            "TPFN",
            1,
            true,
            [
                if_(not_(less(arg(0), int(0x100))), [ret(int(0))]),
                region("TPP1", In::Memory, add(int(TALK), arg(0), nothing()), int(1)),
                field("TPP1", Wide::Byte, false, Others::Kept, &[("TPPF", 8)]),
                ret(path("TPPF")),
            ],
        ),
        name("TPM2", package([int(0), int(0)])),
        name("TPM3", package([int(0), int(0), int(0)])),
        method("_DSM", 4, true, [presence, clearing]),
    ])
}
