# oxhive-engine-float

Floating point as the processor of a guest does it, on any node: the same bits and the same flags, also in what IEEE 754 leaves open. It is for what is
translated; with KVM the processor does it by itself.

```rust
let mut env = Env { round: Round::Up, ..Env::new(Rules::ARM) };
let sum = add(F64(a), F64(b), &mut env);
if env.flags & flag::INEXACT != 0 { /* … */ }
```

- **Numbers** are their bits: `F16`, `F16Alt` (the other half of ARM), `Bf16`, `F32`, `F64`, `F80`, `F128`.
- **`Env`** is how one processor works now: the rounding, the `Rules` and the flags. The flags are only added. Whoever translates keeps one for each
  group of registers that has its own control, and clears what the guest clears.
- **`Rules`** say what each architecture does in its own way: when smallness is seen, which NaN comes out, what infinity by zero gives when a NaN is
  added, whether small numbers are zeros, and what comes out where there is no whole number. There is one for each architecture; a bit of
  control of the guest changes a field (`Rules { only_that_nan: true, ..Rules::ARM }`).
- **Operations**: `add`, `sub`, `mul`, `div`, `sqrt`, `mul_add` (rounded once, with other signs or another scale if asked), `rem` (it also gives the
  quotient, as FPREM wants), `round_to_whole`, `compare`, `extreme` (the four kinds of least and greatest), `scale`, `convert`, `log2`, and to and
  from whole numbers of 8 to 128 bits, with a point if asked. Those with `_to` round once to a smaller format.
- **`estimate`**: the first steps of a division or a root. ARM and RISC-V say every bit of theirs; for the others it is the nearest number.
- **`curve`**: the functions of the 387 (FSIN, FPATAN, FYL2X...) and of the 68881 (FETOX, FACOS, FLOG10...) that are not exact. They are worked out with twice the
  digits and rounded once, so in all that was tried they are the right ones, where a real processor may be one unit away. What
  is exact does not raise inexact, and a real 387 does raise it. The 387 goes round the circle with its pi
  of 66 digits, and so does this one.

## How it is fast

A number is taken apart, worked with exactly, and rounded once. Before that, `F32` and `F64` go by `quick`: the processor of the node does the
operation, and a few more steps give **exactly** what it lost. That says whether it was inexact, and for the other roundings which neighbour is
the right one. Neither the control nor the flags of the node are touched. What is not an everyday number goes by the long way.

Once inexact has been raised, which a guest seldom clears, and to the nearest one, not even that is needed: the result of the node is the result. `mul_add` of
64 bits is quick only then. These go by the processor: add, subtract, multiply, divide, root and `mul_add` of 32 and 64 bits.

Those of 80 and 128 bits, and all of `curve`, are always worked out: `packaging/engine/float/speed.sh` says how long each one takes beside qemu-user.

## How it is proved

| Judge | Where |
|---|---|
| A plain model with whole numbers of 1024 bits, that shares nothing with it | `tests/exact.rs` |
| For `curve`, the other way round: the series of e^x and of the sine with 420 bits say between which two numbers it is | `tests/curves.rs` |
| The processor of the node: SSE, FMA and the 387, or ARM64, with their flags and their NaN | `tests/processor.rs` |
| Berkeley TestFloat 3, against SoftFloat 3 built for five kinds of processor | `packaging/engine/float/testfloat.sh` |
| Each architecture as qemu-user runs it | `packaging/engine/float/probe.sh` |
| The decimal numbers of POWER and those of the VAX, as qemu-user runs them, and Python for the decimal ones | `packaging/engine/float/formats.c`, `try_decimal.py` |
| MicroBlaze, OpenRISC and Hexagon, with programs written by hand | `packaging/engine/float/small.py` |
| How long it takes, beside qemu-user | `packaging/engine/float/speed.sh` |

## What is not here

- `log2` of 80 and 128 bits: no architecture of QEMU 10.0.16 has it.
- The hexadecimal numbers of IBM: no architecture of QEMU 10.0.16 has them.
- The traps: who translates looks at the flags and raises them.
