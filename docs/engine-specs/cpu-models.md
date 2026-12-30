# Models of x86 processors

**What it is.** What a guest sees when it asks its processor what it is (CPUID and the registers of features), for each name that `-cpu` takes, and what happens when this computer cannot give all of it.
Oxhive gives a model to every machine, and a move between nodes depends on both ends giving exactly the same. A bit that changes breaks Windows' licence or a guest that is running.

## Public documents, and what is asked of the program

- Intel SDM volume 2, `CPUID`, and volume 3 for the features of VMX; AMD APM volume 3, appendix E, and the PPR of families 17h and 19h. What each leaf and bit means is there.
- **The content of each model is not written here: it is what the program answers.** `answers.py` has, for `x86_64`:
  - `processors`: the models, their short names, which are old, what each one lacks here; and each one expanded, `static` (over the model `base`) and `full` (every property);
  - `cpuid`: every leaf as the guest reads it, for each model with one core, and for some with other shapes and with an old machine. Translated and with KVM. Beside it, `feature-words` and `filtered-features`: **a model asks for what is in the two together**, and the leaves have only the first;
  - `types`: the properties of a processor, among them one for each feature.
- **A model of ours is right if its leaves are the same as those of that file**, bit by bit, on a computer of the same kind.

## Names

- `-cpu NAME,feature=on,feature=off,...`. A feature alone is `=on`. `+feature` and `-feature` are the older form, and count after all the others whatever the order. Mixing the two forms for the same one gives a warning: `Ambiguous CPU model string. Don't mix both "+X" and "X=on"`. In names, `_` is `-`.
- Every feature has the name that Linux gives it in small letters, with few exceptions, and some have others besides: `sse3` `pni`; `pclmuldq` `pclmulqdq`; `sse4-1` `sse4_1` `sse4.1`, and the same for 4.2; `xd` `nx`; `ffxsr` `fxsr-opt`; `i64` `lm`; `hv-avic` `hv-apicv`. The list with their bits comes from `types` and `cpuid`: turn each one on over `base` and see which bit changes.
- A model may have versions, `NAME-v1`, `NAME-v2`...; each one is the one before and some changes. `NAME` alone is the version that the machine says: for `pc` and `q35`, version 1; for `microvm`, the last one. The other names of a version (`NAME-IBRS`, `NAME-noTSX`...) are in `processors`.
- `host`: all that this computer and KVM can give, with its own name, family, model and stepping. Only with KVM: `CPU model 'host' requires KVM or HVF`. `max`: the same with KVM, and translated, all that the translator knows. `base`: nothing.
- `qemu64` for machines of 64 bits when no model is given, `qemu32` for those of 32.
- `tsc-freq=` takes a size with letters of 1000 (`2.5G`); `tsc-frequency=` a number in Hz.

## From the model to what is seen

In this order:

1. The model, with the changes of its version.
2. With KVM, for the named models only: on, `kvmclock` `kvm-nopiodelay` `kvm-asyncpf` `kvm-steal-time` `kvm-pv-eoi` `kvmclock-stable-bit` `x2apic`; off, `acpi` `monitor` `svm` `kvm-msi-ext-dest-id`. With the interrupt controller of KVM split `kvm-msi-ext-dest-id` is on; without one in the kernel `x2apic` is off.
3. What the version of the machine changes (`machines` in the file of answers), what `-global` says, and what the person gives; the later wins.
4. For `host` and `max`: every feature that this computer can give, except those that the person has set, and except a few that are never on by themselves. **With `migratable=on`, as it is by itself, also except those that cannot be moved**: those that have no name, and `invtsc` unless `tsc-frequency` is given.
5. With more than one thread in a package, `ht` goes on; and if the maker is not Intel or Zhaoxin, `cmp-legacy` too.
6. **A feature that leans on another goes off if the other is off.** If the person had asked for it, that is a feature that cannot be given (`This feature depends on other features that were not requested`):

| Without | These go off |
|---|---|
| `arch-capabilities` | All of the register IA32_ARCH_CAPABILITIES |
| `core-capability` | All of IA32_CORE_CAPABILITY |
| `pdcm` | All of IA32_PERF_CAPABILITIES |
| `vmx` | All the controls of VMX, its basic and miscellaneous ones |
| `lm` | Of VMX, entering in 64 bits; `fred` |
| Secondary controls of VMX | All of them |
| `xsaves`, `rdrand`, `invpcid`, `rdseed`, `rdtscp`, `waitpkg` | The control of VMX of each one |
| `mpx` | Of VMX, those that load and clear its register |
| `ept` | All about EPT in its register of abilities; the unrestricted guest |
| `vpid` | All about VPID in that register |
| VM functions | All of them |
| `svm` | All the features of SVM |
| `intel-pt` | All of leaf 0x14 ECX |
| `lkgs` | `fred` |
| `sgx` | `sgxlc` and all of leaf 0x12 |
| `avx10-128`; `avx10-256` | `avx10-256`; `avx10-512` |
| Any width of AVX10; `avx10` | `avx10`; all of leaf 0x24 EBX |

7. Without KVM or with `kvm=off`, all the features of leaf 0x40000001 go off.
8. **The components of XSAVE** come from the features and cannot be set: each one is there if one of its features is. Without `xsave`, none.
9. **The highest leaf**, `level`, `xlevel` and `xlevel2`, unless they are given: that of the model (`min-level`, `min-xlevel`, `min-xlevel2`), and as much as is needed for each feature that is on. Leaf 7 always counts; the rest only with `full-cpuid-auto-level=on`, as it is by itself: the leaf of each feature; 0x14 for `intel-pt`; 0x1F if there is more than one die or module and the
   maker is Intel; 0x24 for `avx10`; 0x12 for `sgx`; 0x8000000A for `svm`; 0x8000001F with SEV; 0x80000021 if it has any feature. The highest subleaf of 7 likewise.
10. **What this computer cannot give goes off**, one by one, for each bit of each leaf and register. The person sees a warning for each: `host doesn't support requested feature: CPUID.07H:EBX.avx2 [bit 5]` (`MSR(48BH).vmx-... [bit N]` for the registers;
    `TCG doesn't support requested feature` when it translates), unless `check=off`. With `enforce=on` the machine does not start: `Host doesn't support requested features`, or `TCG doesn't...`. `intel-pt` goes off too if this computer does not give all that is told in leaf 0x14, as it is fixed.
11. For AMD, the bits of 0x80000001 EDX that repeat those of leaf 1 EDX are made the same. Only for `AuthenticAMD`, not for `HygonGenuine`.

The highest leaf (9) is worked out before what this computer cannot give is taken away (10): `EPYC-Genoa` keeps 0x80000022 as its highest although that leaf ends in zeros.

**What KVM offers is corrected before it is used** in 10 and by `host` and `max`. All these bits count as offered though the kernel does not tell them:

| Where | Bits |
|---|---|
| Leaf 1 EDX | `mtrr`, `pat`, `mce`, `mca`, `ht` |
| Leaf 1 ECX | `hypervisor`; `tsc-deadline` if the kernel can keep that timer and has the interrupts; `monitor` with `-overcommit cpu-pm=on` if the kernel lets MWAIT through |
| Leaf 6 EAX | `arat` |
| Leaf 7 | If this processor has them, asked to itself and not to the kernel: `erms`, `fsrm`, `fzrm`, `fsrs`, `fsrc`, `mcdt-no` |
| 0x80000001 ECX | `topoext` |
| 0x80000001 EDX | Those that AMD repeats from leaf 1, also on an Intel: that is why `max,migratable=off` has them there |
| 0x80000007 EBX | `overflow-recov`, `succor` |
| 0x40000001 | `kvm-hint-dedicated`; `kvm-msi-ext-dest-id` with the interrupts split between kernel and program |
| Register 0x10A | `fb-clear` (17), only if the kernel gives the five of not being vulnerable: `mds-no` (5), `taa-no` (8), `sbdr-ssdp-no` (13), `fbsdp-no` (14) and `psdp-no` (15). Nothing else of 0x10A is changed |
| Register 0x48B, from a kernel that does not list it | The controls of `xsaves`, `rdrand`, `invpcid`, `rdseed` and `rdtscp`, each if its feature is offered |

And these are taken away: `x2apic` and `kvm-pv-unhalt` if the interrupts are not in the kernel; `arch-capabilities` if the kernel does not list register 0x10A; `hle` and `rtm` on the Intel processors where they do not work (family 6: model 63 before stepping 4, and 60, 69 and 70). Subleaf 0 of leaf 0xD (EAX and EDX) comes from the question that also counts what a process has to ask for, if the kernel has it. A confidential machine has its own corrections after these.

**With KVM a named model says the maker of this computer**, unless `vendor=` is given: `Skylake-Server` says `AuthenticAMD` on an AMD. And `vme` is on with KVM and off when it translates.

## Leaves that are made and not kept

Everything is of the processor that asks. APIC id: see [the last section](#places). A leaf that is not here has zeros.

- **Above the limit.** From 0xC0000000 the limit is `xlevel2`; from 0x80000000, `xlevel`; from 0x40000000, 0x40000001; the rest, `level`. A leaf above its limit gives what the leaf `level` gives, with the same subleaf. With KVM it is the kernel that does it.
- **1.** EBX: 31-24 the APIC id; 23-16, with more than one thread in the package, for Intel and Zhaoxin the power of two that holds them all, and for the rest how many there are, 255 at most; 15-8 is 8. OSXSAVE follows CR4. PDCM is off without `pmu=on`.
- **2, 4, 0x80000005, 0x80000006, 0x8000001D**, caches: next section.
- **5.** From this computer if `-overcommit cpu-pm=on`; ECX always has 3.
- **7.** OSPKE follows CR4.
- **0xA, 0x1C, 0xD.F, 0x80000022**: only with `pmu=on`, what KVM gives.
- **0xB.** Off with `cpuid-0xb=off`. Subleaf 0: the threads of a core, type 1; subleaf 1: those of the package, type 2; the rest, type 0. ECX has the subleaf also in those that are not valid, and EDX always the APIC id.
- **0x1F.** Zeros if there is only one die and one module. If not, one subleaf for each of thread (1), core (2), module (3), die (5) that the shape has, and one of type 0 at the end.
- **0xD.** Sizes and places of the components: with KVM those of this computer, translated those of the SDM in its usual order. Subleaf 0 EBX is the size for all that is offered with KVM, and for what is on in XCR0 when it translates. Subleaf 1 EBX is the compacted size of all, those of the supervisor included.
- **0x12**: only with KVM and `sgx`: what KVM gives, cut to what is on; its memory, in subleaves from 2.
- **0x14.** Fixed: subleaf 0 EAX 1, EBX 0xF, ECX 7 (and LIP if it is on); subleaf 1 EAX 0x02490002, EBX 0x003F1FFF.
- **0x1D, 0x1E** with `amx-tile`. 0x1D: subleaf 0 EAX 1; subleaf 1 EAX 0x04002000, EBX 0x00080040, ECX 16. 0x1E: subleaf 0 EBX 0x00004010.
- **0x24.** Subleaf 0 EBX: the version of AVX10 in 7-0, and the widths.
- **0x40000000.** Translating, `TCGTCGTCGTCG`, up to 0x40000001, unless `tcg-cpuid=off`. With KVM they are in the page about KVM.
- **0x80000001** EAX is that of leaf 1. Translating, for Intel, SYSCALL is seen only in 64 bits.
- **0x80000008.** EAX: 7-0 the bits of an address, 15-8 those of a virtual one (48, or 57 with `la57`) and 23-16 `guest-phys-bits`, these two only in 64 bits. ECX with more than one thread in the package: 15-12 how many bits of the APIC id are inside it, 7-0 how many threads less one.
- **0x8000000A** with `svm`: EAX 1, EBX 16.
- **0x8000001E.** EAX the APIC id; EBX 15-8 threads of a core less one, 7-0 the core in its die; ECX 7-0 the package. With `legacy-multi-node=on`: 7-0 the die counting all, 15-8 dies of a package less one. Zeros if the core is above 255.
- **0x8000001D, 0x8000001E** are told whether `topoext` is on or not, to all that their limit (`xlevel`) lets through; the third level of the first also with `l3-cache=off`.
- **0xC0000001** EAX is the signature, as that of leaf 1.
- **0x40000010**, with KVM, `invtsc` or `tsc-frequency`, and `vmware-cpuid-freq`: EAX the kHz of the TSC, EBX 1000000, the rest 0; and then EAX of 0x40000000 is 0x40000010.
- **0x8000001F** with SEV: EAX 2, and 8 with ES, 0x10 with SNP; EBX 5-0 the bit of encryption, 11-6 how many bits of address are lost.

**Bits of an address.** `phys-bits`; by itself 0, and then 40 when it translates. With `host-phys-bits=on`, as it is in `host`, in `max` and in every processor of a `microvm`, those of this computer, no more than `host-phys-bits-limit` if there is one. It is between 32 and 52: `phys-bits should be between 32 and 52  (but is N)`. In 32 bits it is 36 with
`pae` or `pse36`, or else 32, and cannot be given.

**Microcode.** `ucode-rev`: by itself 0x01000065 for AMD and 0x100000000 for the rest; in `host` and `max` with KVM, that of this computer.

## Caches

`host-cache-info=on` passes those of this computer, with the bits about sharing of leaf 4 made to fit the machine. If not, a model either has caches of its own or takes some that are the same for all, `legacy-cache=on`; which one is seen in `cpuid`. `CPU model 'X' doesn't support legacy-cache=off` if it has none. Those that are the same for all are not
the same in every leaf: 2 MiB of the second level in leaf 2, 4 MiB in leaf 4, 512 KiB in those of AMD, and the first level of 32 KiB in Intel's and 64 KiB in AMD's. That is how it has always been and guests may not see it change.

- For AMD, leaves 2 and 4 are zeros since the machines 6.0 (`x-vendor-cpuid-only`); only for `AuthenticAMD`, not for `HygonGenuine`. Bit 2 of EDX in 0x8000001D is taken away by another option, `x-amd-topoext-features-only`, on by itself, which leaves only its bits 0 and 1.
- `l3-cache=off` leaves out the third level in all of them.
- EDX of the third level in 0x8000001D, before that bit 2 is taken away: 6 in `EPYC` v1 to v3, `Dhyana`, `EPYC-Rome` v1 and v2, `EPYC-Milan` v1; 2 in `EPYC-v4`, `EPYC-Rome` v3 and v4, `EPYC-Milan-v2` and `EPYC-Genoa`.
- In leaf 2, a second level of 1 MiB and 8 ways is 0x87.
- Leaf 2 gives one byte for each cache, or 0xFF if there is none for that size, which sends to leaf 4.
- Sharing, in 4 and 0x8000001D, is the power of two that holds the threads of a core, module, die or package, less one. By itself the first two levels are of a core and the third of a die, or of the package where there are no dies. `-machine smp-cache.N.cache=,smp-cache.N.topology=` changes it.
- With `x-l1-cache-per-thread=off`, the first level says that nobody shares it.

## `host` and `max`, with KVM

- `lmce` is on if bit 27 of what `KVM_X86_GET_MCE_CAP_SUPPORTED` gives is. The version of AVX10 is bits 7-0 of EBX of the leaf 0x24 that the kernel gives. `overflow-recov` and `succor` are put on only if the maker is AMD. `model-id` comes from the CPUID of the computer itself.
- The kernel is not given the subleaves of 0xD whose EAX is 0. It offers the tiles of AMX only after `ARCH_REQ_XCOMP_GUEST_PERM`.

## Places

The APIC id joins thread, core, module, die and package, from the lowest bits, each one with the bits that hold how many there are of it (0 bits if there is one). So with 3 cores the package begins every 4. From 255 up it needs x2APIC. `-smp` is in [command-line.md](command-line.md).

## What it says when it cannot

Seen in a QEMU 10.0.13 that runs, by the writer of the models, as well as what this page says of the maker, of `vme`, of the highest leaf and of `HygonGenuine`:

- A model that does not exist, when a machine starts: `unable to find CPU model 'X'`. `CPU model 'X' not found` is only the answer to the order of QMP.
- With KVM, `phys-bits` other than that of the computer only gives a warning: `Host physical bits (48) does not match phys-bits property (60)`.
- `enforce=on` with `check=off` refuses the machine too, and no warning says why.
- Some helps of Hyper-V: `hv-evmcs` is refused on AMD, `hv-stimer` without `hv-time`, and `hv-synic` without `hv-vpindex`.
- What was warned of before an error comes after it, each in its line.
- `vendor=` of another length: `value of property 'vendor' must consist of exactly 12 characters`.

## Orders of QMP

`query-cpu-definitions`: `unavailable-features` has the properties that would go off here, also `type` if the model cannot be made at all; without KVM, those that the translator lacks. `query-cpu-model-expansion` with `static` gives `base` and what is on or off over it; with `full`, every property. Neither takes away what this computer cannot give. A model that
does not exist: `CPU model 'X' not found`.

## What the tests ask

- `test-x86-cpuid-compat`: with qemu64, 486, pentium, Opteron and others, `level`, `min-level` and the like for a lot of combinations, and in machines from 2.4 on; whether one that is given wins over the one that is worked out; and turning features on and off in both forms.
- `cpu-plug-test`, `pc_cpu_hotplug_props`: taking and putting processors by their places.
- Functional: `x86_cpu_model_versions` (which version is each name in each machine, and that `arch-capabilities` is not on in old ones), `cpu_queries` (every model can be expanded), `mem_addr_space` (memory above what `phys-bits` lets).
- `bios-tables-test`, for the tables that have the places of the processors.

## Limits

- `Host doesn't support requested features` says which too, besides the warnings before it.
- What this computer gives beyond the model is not told to the guest, but KVM does not stop it from using it. It is so in every hypervisor and it is said here so that nobody relies on it as a wall.

What was added on 2026-12-30 (0x8000001D, 0x8000001E, 0xC0000001, 0x40000010, the byte 0x87, `host` and `max`, the order of the warnings) was seen by the writer of the models in 10.0.13, on an AMD and an Intel.

Described from: 2026-12-29, QEMU 10.0.16. Opened: `target/i386/cpu.c`, except the tables of models and of their caches, which were only seen through their answers; parts of `target/i386/host-cpu.c`, `target/i386/kvm/kvm-cpu.c`.

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- faults and warnings of -cpu
- names, versions and properties

The rest was only read. Of weight: what each model has, which `answers.py` takes from the program and is not said here by hand; and the warnings for each feature that is lacking.
