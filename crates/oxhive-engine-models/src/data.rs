// Public: what a QEMU that runs answers to anybody who asks it, gathered by packaging/engine/models.py and written by packaging/engine/models-data.py
//! Of the program: 10.0.13 (Debian 1:10.0.13+ds-0+deb13u1). Do not change it by hand.
use crate::words::{At, Changes, Reg::*, Word};

pub(crate) const COUNT: usize = 43;
pub(crate) static WORDS: [Word; COUNT] = [
    Word { at: At::Leaf(0x1, 0, Edx), names: &[(0, &["fpu"]), (1, &["vme"]), (2, &["de"]), (3, &["pse"]), (4, &["tsc"]), (5, &["msr"]), (6, &["pae"]), (7, &["mce"]), (8, &["cx8"]), (9, &["apic"]), (11, &["sep"]), (12, &["mtrr"]), (13, &["pge"]), (14, &["mca"]), (15, &["cmov"]), (16, &["pat"]), (17, &["pse36"]), (18, &["pn"]), (19, &["clflush"]), (21, &["ds"]), (22, &["acpi"]), (23, &["mmx"]), (24, &["fxsr"]), (25, &["sse"]), (26, &["sse2"]), (27, &["ss"]), (28, &["ht"]), (29, &["tm"]), (30, &["ia64"]), (31, &["pbe"])] },
    Word { at: At::Leaf(0x1, 0, Ecx), names: &[(0, &["pni", "sse3"]), (1, &["pclmulqdq", "pclmuldq"]), (2, &["dtes64"]), (3, &["monitor"]), (4, &["ds-cpl", "ds_cpl"]), (5, &["vmx"]), (6, &["smx"]), (7, &["est"]), (8, &["tm2"]), (9, &["ssse3"]), (10, &["cid"]), (12, &["fma"]), (13, &["cx16"]), (14, &["xtpr"]), (15, &["pdcm"]), (17, &["pcid"]), (18, &["dca"]), (19, &["sse4.1", "sse4-1", "sse4_1"]), (20, &["sse4.2", "sse4-2", "sse4_2"]), (21, &["x2apic"]), (22, &["movbe"]), (23, &["popcnt"]), (24, &["tsc-deadline"]), (25, &["aes"]), (26, &["xsave"]), (28, &["avx"]), (29, &["f16c"]), (30, &["rdrand"]), (31, &["hypervisor"])] },
    Word { at: At::Leaf(0x7, 0, Ebx), names: &[(0, &["fsgsbase"]), (1, &["tsc-adjust", "tsc_adjust"]), (2, &["sgx"]), (3, &["bmi1"]), (4, &["hle"]), (5, &["avx2"]), (6, &["fdp-excptn-only"]), (7, &["smep"]), (8, &["bmi2"]), (9, &["erms"]), (10, &["invpcid"]), (11, &["rtm"]), (13, &["zero-fcs-fds"]), (14, &["mpx"]), (16, &["avx512f"]), (17, &["avx512dq"]), (18, &["rdseed"]), (19, &["adx"]), (20, &["smap"]), (21, &["avx512ifma"]), (22, &["pcommit"]), (23, &["clflushopt"]), (24, &["clwb"]), (25, &["intel-pt"]), (26, &["avx512pf"]), (27, &["avx512er"]), (28, &["avx512cd"]), (29, &["sha-ni"]), (30, &["avx512bw"]), (31, &["avx512vl"])] },
    Word { at: At::Leaf(0x7, 0, Ecx), names: &[(1, &["avx512vbmi"]), (2, &["umip"]), (3, &["pku"]), (5, &["waitpkg"]), (6, &["avx512vbmi2"]), (8, &["gfni"]), (9, &["vaes"]), (10, &["vpclmulqdq"]), (11, &["avx512vnni"]), (12, &["avx512bitalg"]), (14, &["avx512-vpopcntdq"]), (16, &["la57"]), (22, &["rdpid"]), (24, &["bus-lock-detect"]), (25, &["cldemote"]), (27, &["movdiri"]), (28, &["movdir64b"]), (30, &["sgxlc"]), (31, &["pks"])] },
    Word { at: At::Leaf(0x7, 0, Edx), names: &[(2, &["avx512-4vnniw"]), (3, &["avx512-4fmaps"]), (4, &["fsrm"]), (8, &["avx512-vp2intersect"]), (10, &["md-clear"]), (14, &["serialize"]), (16, &["tsx-ldtrk"]), (19, &["arch-lbr"]), (22, &["amx-bf16"]), (23, &["avx512-fp16"]), (24, &["amx-tile"]), (25, &["amx-int8"]), (26, &["spec-ctrl"]), (27, &["stibp"]), (28, &["flush-l1d"]), (29, &["arch-capabilities"]), (30, &["core-capability"]), (31, &["ssbd"])] },
    Word { at: At::Leaf(0x7, 1, Eax), names: &[(0, &["sha512"]), (1, &["sm3"]), (2, &["sm4"]), (4, &["avx-vnni"]), (5, &["avx512-bf16"]), (7, &["cmpccxadd"]), (10, &["fzrm"]), (11, &["fsrs"]), (12, &["fsrc"]), (17, &["fred"]), (18, &["lkgs"]), (19, &["wrmsrns"]), (21, &["amx-fp16"]), (23, &["avx-ifma"]), (26, &["lam"])] },
    Word { at: At::Leaf(0x80000001, 0, Edx), names: &[(11, &["syscall"]), (20, &["nx", "xd"]), (22, &["mmxext"]), (25, &["fxsr-opt", "ffxsr", "fxsr_opt"]), (26, &["pdpe1gb"]), (27, &["rdtscp"]), (29, &["lm", "i64"]), (30, &["3dnowext"]), (31, &["3dnow"])] },
    Word { at: At::Leaf(0x80000001, 0, Ecx), names: &[(0, &["lahf-lm", "lahf_lm"]), (1, &["cmp-legacy", "cmp_legacy"]), (2, &["svm"]), (3, &["extapic"]), (4, &["cr8legacy"]), (5, &["abm"]), (6, &["sse4a"]), (7, &["misalignsse"]), (8, &["3dnowprefetch"]), (9, &["osvw"]), (10, &["ibs"]), (11, &["xop"]), (12, &["skinit"]), (13, &["wdt"]), (15, &["lwp"]), (16, &["fma4"]), (17, &["tce"]), (19, &["nodeid-msr", "nodeid_msr"]), (21, &["tbm"]), (22, &["topoext"]), (23, &["perfctr-core", "perfctr_core"]), (24, &["perfctr-nb", "perfctr_nb"])] },
    Word { at: At::Leaf(0x80000007, 0, Ebx), names: &[(0, &["overflow-recov"]), (1, &["succor"])] },
    Word { at: At::Leaf(0x80000007, 0, Edx), names: &[(8, &["invtsc"])] },
    Word { at: At::Leaf(0x80000008, 0, Ebx), names: &[(0, &["clzero"]), (2, &["xsaveerptr"]), (9, &["wbnoinvd"]), (12, &["ibpb"]), (14, &["ibrs"]), (15, &["amd-stibp"]), (17, &["stibp-always-on"]), (24, &["amd-ssbd"]), (25, &["virt-ssbd"]), (26, &["amd-no-ssb"]), (28, &["amd-psfd"])] },
    Word { at: At::Leaf(0x80000021, 0, Eax), names: &[(0, &["no-nested-data-bp"]), (2, &["lfence-always-serializing"]), (6, &["null-sel-clr-base"]), (8, &["auto-ibrs"]), (24, &["eraps"]), (27, &["sbpb"]), (28, &["ibpb-brtype"]), (29, &["srso-no"]), (30, &["srso-user-kernel-no"])] },
    Word { at: At::Leaf(0x80000021, 0, Ebx), names: &[] },
    Word { at: At::Leaf(0x80000022, 0, Eax), names: &[(0, &["perfmon-v2"])] },
    Word { at: At::Leaf(0xc0000001, 0, Edx), names: &[(2, &["xstore"]), (3, &["xstore-en"]), (6, &["xcrypt"]), (7, &["xcrypt-en"]), (8, &["ace2"]), (9, &["ace2-en"]), (10, &["phe"]), (11, &["phe-en"]), (12, &["pmm"]), (13, &["pmm-en"])] },
    Word { at: At::Leaf(0x40000001, 0, Eax), names: &[(0, &["kvmclock"]), (1, &["kvm-nopiodelay", "kvm_nopiodelay"]), (2, &["kvm-mmu", "kvm_mmu"]), (3, &["kvmclock"]), (4, &["kvm-asyncpf", "kvm_asyncpf"]), (5, &["kvm-steal-time", "kvm_steal_time"]), (6, &["kvm-pv-eoi", "kvm_pv_eoi"]), (7, &["kvm-pv-unhalt", "kvm_pv_unhalt"]), (9, &["kvm-pv-tlb-flush"]), (10, &["kvm-asyncpf-vmexit"]), (11, &["kvm-pv-ipi"]), (12, &["kvm-poll-control", "kvm_poll_control"]), (13, &["kvm-pv-sched-yield"]), (14, &["kvm-asyncpf-int", "kvm_asyncpf_int"]), (15, &["kvm-msi-ext-dest-id"]), (24, &["kvmclock-stable-bit"])] },
    Word { at: At::Leaf(0x40000001, 0, Edx), names: &[(0, &["kvm-hint-dedicated"])] },
    Word { at: At::Leaf(0x8000000a, 0, Edx), names: &[(0, &["npt"]), (1, &["lbrv"]), (2, &["svm-lock", "svm_lock"]), (3, &["nrip-save", "nrip_save"]), (4, &["tsc-scale", "tsc_scale"]), (5, &["vmcb-clean", "vmcb_clean"]), (6, &["flushbyasid"]), (7, &["decodeassists"]), (10, &["pause-filter", "pause_filter"]), (12, &["pfthreshold"]), (13, &["avic"]), (15, &["v-vmsave-vmload"]), (16, &["vgif"]), (25, &["vnmi"]), (28, &["svme-addr-chk"])] },
    Word { at: At::Leaf(0xd, 1, Eax), names: &[(0, &["xsaveopt"]), (1, &["xsavec"]), (2, &["xgetbv1"]), (3, &["xsaves"]), (4, &["xfd"])] },
    Word { at: At::Leaf(0x6, 0, Eax), names: &[(2, &["arat"])] },
    Word { at: At::Leaf(0xd, 0, Eax), names: &[] },
    Word { at: At::Leaf(0xd, 0, Edx), names: &[] },
    Word { at: At::Msr(0x10a), names: &[(0, &["rdctl-no"]), (1, &["ibrs-all"]), (2, &["rsba"]), (3, &["skip-l1dfl-vmentry"]), (4, &["ssb-no"]), (5, &["mds-no"]), (6, &["pschange-mc-no"]), (7, &["tsx-ctrl"]), (8, &["taa-no"]), (13, &["sbdr-ssdp-no"]), (14, &["fbsdp-no"]), (15, &["psdp-no"]), (17, &["fb-clear"]), (20, &["bhi-no"]), (24, &["pbrsb-no"]), (26, &["gds-no"]), (27, &["rfds-no"]), (28, &["rfds-clear"])] },
    Word { at: At::Msr(0xcf), names: &[(5, &["split-lock-detect"])] },
    Word { at: At::Msr(0x345), names: &[(13, &["full-width-write"])] },
    Word { at: At::Msr(0x48e), names: &[(2, &["vmx-vintr-pending"]), (3, &["vmx-tsc-offset"]), (7, &["vmx-hlt-exit"]), (9, &["vmx-invlpg-exit"]), (10, &["vmx-mwait-exit"]), (11, &["vmx-rdpmc-exit"]), (12, &["vmx-rdtsc-exit"]), (15, &["vmx-cr3-load-noexit"]), (16, &["vmx-cr3-store-noexit"]), (19, &["vmx-cr8-load-exit"]), (20, &["vmx-cr8-store-exit"]), (21, &["vmx-flexpriority"]), (22, &["vmx-vnmi-pending"]), (23, &["vmx-movdr-exit"]), (24, &["vmx-io-exit"]), (25, &["vmx-io-bitmap"]), (27, &["vmx-mtf"]), (28, &["vmx-msr-bitmap"]), (29, &["vmx-monitor-exit"]), (30, &["vmx-pause-exit"]), (31, &["vmx-secondary-ctls"])] },
    Word { at: At::Msr(0x48b), names: &[(0, &["vmx-apicv-xapic"]), (1, &["vmx-ept"]), (2, &["vmx-desc-exit"]), (3, &["vmx-rdtscp-exit"]), (4, &["vmx-apicv-x2apic"]), (5, &["vmx-vpid"]), (6, &["vmx-wbinvd-exit"]), (7, &["vmx-unrestricted-guest"]), (8, &["vmx-apicv-register"]), (9, &["vmx-apicv-vid"]), (10, &["vmx-ple"]), (11, &["vmx-rdrand-exit"]), (12, &["vmx-invpcid-exit"]), (13, &["vmx-vmfunc"]), (14, &["vmx-shadow-vmcs"]), (15, &["vmx-encls-exit"]), (16, &["vmx-rdseed-exit"]), (17, &["vmx-pml"]), (20, &["vmx-xsaves"]), (25, &["vmx-tsc-scaling"]), (26, &["vmx-enable-user-wait-pause"])] },
    Word { at: At::Msr(0x48d), names: &[(0, &["vmx-intr-exit"]), (3, &["vmx-nmi-exit"]), (5, &["vmx-vnmi"]), (6, &["vmx-preemption-timer"]), (7, &["vmx-posted-intr"])] },
    Word { at: At::Msr(0x48f), names: &[(2, &["vmx-exit-nosave-debugctl"]), (12, &["vmx-exit-load-perf-global-ctrl"]), (15, &["vmx-exit-ack-intr"]), (18, &["vmx-exit-save-pat"]), (19, &["vmx-exit-load-pat"]), (20, &["vmx-exit-save-efer"]), (21, &["vmx-exit-load-efer"]), (22, &["vmx-exit-save-preemption-timer"]), (23, &["vmx-exit-clear-bndcfgs"]), (25, &["vmx-exit-clear-rtit-ctl"]), (29, &["vmx-exit-load-pkrs"]), (31, &["vmx-exit-secondary-ctls"])] },
    Word { at: At::Msr(0x490), names: &[(2, &["vmx-entry-noload-debugctl"]), (9, &["vmx-entry-ia32e-mode"]), (13, &["vmx-entry-load-perf-global-ctrl"]), (14, &["vmx-entry-load-pat"]), (15, &["vmx-entry-load-efer"]), (16, &["vmx-entry-load-bndcfgs"]), (18, &["vmx-entry-load-rtit-ctl"]), (22, &["vmx-entry-load-pkrs"]), (23, &["vmx-entry-load-fred"])] },
    Word { at: At::Msr(0x485), names: &[(5, &["vmx-store-lma"]), (6, &["vmx-activity-hlt"]), (7, &["vmx-activity-shutdown"]), (8, &["vmx-activity-wait-sipi"]), (29, &["vmx-vmwrite-vmexit-fields"]), (30, &["vmx-zero-len-inject"])] },
    Word { at: At::Msr(0x48c), names: &[(0, &["vmx-ept-execonly"]), (6, &["vmx-page-walk-4"]), (7, &["vmx-page-walk-5"]), (16, &["vmx-ept-2mb"]), (17, &["vmx-ept-1gb"]), (20, &["vmx-invept"]), (21, &["vmx-eptad"]), (22, &["vmx-ept-advanced-exitinfo"]), (25, &["vmx-invept-single-context"]), (26, &["vmx-invept-all-context"]), (32, &["vmx-invvpid"]), (40, &["vmx-invvpid-single-addr"]), (41, &["vmx-invept-single-context"]), (42, &["vmx-invvpid-all-context"]), (43, &["vmx-invept-single-context-noglobals"])] },
    Word { at: At::Msr(0x480), names: &[(54, &["vmx-ins-outs"]), (55, &["vmx-true-ctls"]), (56, &["vmx-any-errcode"]), (58, &["vmx-nested-exception"])] },
    Word { at: At::Msr(0x491), names: &[(0, &["vmx-eptp-switching"])] },
    Word { at: At::Leaf(0x14, 0, Ecx), names: &[(31, &["intel-pt-lip"])] },
    Word { at: At::Leaf(0x12, 0, Eax), names: &[(0, &["sgx1"]), (1, &["sgx2"]), (11, &["sgx-edeccssa"])] },
    Word { at: At::Leaf(0x12, 0, Ebx), names: &[(0, &["sgx-exinfo"])] },
    Word { at: At::Leaf(0x12, 1, Eax), names: &[(1, &["sgx-debug"]), (2, &["sgx-mode64"]), (4, &["sgx-provisionkey"]), (5, &["sgx-tokenkey"]), (7, &["sgx-kss"]), (10, &["sgx-aex-notify"])] },
    Word { at: At::Leaf(0xd, 1, Ecx), names: &[] },
    Word { at: At::Leaf(0xd, 1, Edx), names: &[] },
    Word { at: At::Leaf(0x7, 1, Edx), names: &[(4, &["avx-vnni-int8"]), (5, &["avx-ne-convert"]), (8, &["amx-complex"]), (10, &["avx-vnni-int16"]), (14, &["prefetchiti"]), (19, &["avx10"])] },
    Word { at: At::Leaf(0x7, 2, Edx), names: &[(0, &["intel-psfd"]), (1, &["ipred-ctrl"]), (2, &["rrsba-ctrl"]), (3, &["ddpd-u"]), (4, &["bhi-ctrl"]), (5, &["mcdt-no"])] },
    Word { at: At::Leaf(0x24, 0, Ebx), names: &[(16, &["avx10-128"]), (17, &["avx10-256"]), (18, &["avx10-512"])] },
];

/// One version of a model: its numbers, and its features by the place of their word.
pub(crate) struct Version {
    pub number: u8,
    pub family: u32,
    pub model: u32,
    pub stepping: u32,
    /// The highest leaves by itself: `level`, `xlevel` and `xlevel2`.
    pub levels: [u32; 3],
    pub avx10: u8,
    pub vendor: &'static str,
    pub id: &'static str,
    /// Whether it has caches of its own.
    pub caches: bool,
    pub has: &'static [(u8, u64)],
}
pub(crate) struct Model {
    pub name: &'static str,
    pub deprecated: bool,
    /// The versions, and the other names of some of them.
    pub versions: &'static [Version],
    pub others: &'static [(&'static str, u8)],
}
pub(crate) static MODELS: &[Model] = &[
    Model { name: "486", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 4, model: 8, stepping: 0, levels: [0x1, 0x0, 0x0], avx10: 0, vendor: "GenuineIntel", id: "", caches: false, has: &[(0, 0xb), (1, 0x80000000)] },
    ] },
    Model { name: "athlon", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 2, stepping: 3, levels: [0x2, 0x80000008, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "QEMU Virtual CPU version 2.5+", caches: false, has: &[(0, 0x783fbff), (1, 0x80000000), (6, 0xc0400000)] },
    ] },
    Model { name: "Broadwell", deprecated: false, others: &[("Broadwell-IBRS", 3), ("Broadwell-noTSX", 2), ("Broadwell-noTSX-IBRS", 4)], versions: &[
        Version { number: 1, family: 6, model: 61, stepping: 2, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Broadwell)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c0fb9), (6, 0x28100800), (7, 0x121), (18, 0x1), (19, 0x4)] },
        Version { number: 2, family: 6, model: 61, stepping: 2, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Broadwell, no TSX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c07a9), (6, 0x28100800), (7, 0x121), (18, 0x1), (19, 0x4)] },
        Version { number: 3, family: 6, model: 61, stepping: 2, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Broadwell, IBRS)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c0fb9), (4, 0x4000000), (6, 0x28100800), (7, 0x121), (18, 0x1), (19, 0x4)] },
        Version { number: 4, family: 6, model: 61, stepping: 2, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Broadwell, no TSX, IBRS)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c07a9), (4, 0x4000000), (6, 0x28100800), (7, 0x121), (18, 0x1), (19, 0x4)] },
    ] },
    Model { name: "Cascadelake-Server", deprecated: false, others: &[("Cascadelake-Server-noTSX", 3)], versions: &[
        Version { number: 1, family: 6, model: 85, stepping: 6, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Cascadelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f0fb9), (3, 0x808), (4, 0x84000000), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 2, family: 6, model: 85, stepping: 6, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Cascadelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f0fb9), (3, 0x808), (4, 0xa4000000), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4), (22, 0x2b)] },
        Version { number: 3, family: 6, model: 85, stepping: 6, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Cascadelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f07a9), (3, 0x808), (4, 0xa4000000), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4), (22, 0x2b)] },
        Version { number: 4, family: 6, model: 85, stepping: 6, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Cascadelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f07a9), (3, 0x808), (4, 0xa4000000), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4), (22, 0x2b)] },
        Version { number: 5, family: 6, model: 85, stepping: 6, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Cascadelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f07a9), (3, 0x808), (4, 0xa4000000), (6, 0x2c100800), (7, 0x121), (18, 0xf), (19, 0x4), (22, 0x2b)] },
    ] },
    Model { name: "ClearwaterForest", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 221, stepping: 0, levels: [0x23, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (ClearwaterForest)", caches: false, has: &[(0, 0xf8bfbff), (1, 0xf7fa3203), (2, 0x219c07ab), (3, 0x1b40070c), (4, 0xa4004010), (5, 0x4800897), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0xf), (19, 0x4), (22, 0xd10e06b), (40, 0x4430), (41, 0x3f)] },
    ] },
    Model { name: "Conroe", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 15, stepping: 3, levels: [0xa, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Celeron_4x0 (Conroe/Merom Class Core 2)", caches: false, has: &[(0, 0x78bfbff), (1, 0x80000201), (6, 0x20100800), (7, 0x1)] },
    ] },
    Model { name: "Cooperlake", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 85, stepping: 10, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Cooperlake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f0fb9), (3, 0x808), (4, 0xac000000), (5, 0x20), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4), (22, 0x16b)] },
        Version { number: 2, family: 6, model: 85, stepping: 10, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Cooperlake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f0fb9), (3, 0x808), (4, 0xac000000), (5, 0x20), (6, 0x2c100800), (7, 0x121), (18, 0xf), (19, 0x4), (22, 0x16b)] },
    ] },
    Model { name: "core2duo", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 15, stepping: 11, levels: [0xa, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel(R) Core(TM)2 Duo CPU     T7700  @ 2.40GHz", caches: false, has: &[(0, 0xfcbfbff), (1, 0x80002209), (6, 0x20100800), (7, 0x1)] },
    ] },
    Model { name: "coreduo", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 14, stepping: 8, levels: [0xa, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Genuine Intel(R) CPU           T2600  @ 2.16GHz", caches: false, has: &[(0, 0xfc9fbff), (1, 0x80000009), (6, 0x100000)] },
    ] },
    Model { name: "Denverton", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 95, stepping: 1, levels: [0x15, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Atom Processor (Denverton)", caches: false, has: &[(0, 0x78bfbff), (1, 0xc7f8220b), (2, 0x20944281), (4, 0xa4000000), (6, 0x2c100800), (7, 0x101), (18, 0x7), (19, 0x4), (22, 0x9)] },
        Version { number: 2, family: 6, model: 95, stepping: 1, levels: [0x15, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Atom Processor (Denverton)", caches: false, has: &[(0, 0x78bfbff), (1, 0xc7f82203), (2, 0x20940281), (4, 0xa4000000), (6, 0x2c100800), (7, 0x101), (18, 0x7), (19, 0x4), (22, 0x9)] },
        Version { number: 3, family: 6, model: 95, stepping: 1, levels: [0x15, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Atom Processor (Denverton)", caches: false, has: &[(0, 0x78bfbff), (1, 0xc7f82203), (2, 0x20940281), (4, 0xa4000000), (6, 0x2c100800), (7, 0x101), (18, 0xf), (19, 0x4), (22, 0x9)] },
    ] },
    Model { name: "Dhyana", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 24, model: 0, stepping: 1, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "HygonGenuine", id: "Hygon Dhyana Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf4d83209), (2, 0x9c01a9), (6, 0x2e500800), (7, 0x4003f5), (10, 0x1000), (17, 0x9), (18, 0x7), (19, 0x4)] },
        Version { number: 2, family: 24, model: 0, stepping: 1, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "HygonGenuine", id: "Hygon Dhyana Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf4d83209), (2, 0x9c01a9), (6, 0x2e500800), (7, 0x4003f5), (10, 0x1000), (17, 0x9), (18, 0xf), (19, 0x4)] },
    ] },
    Model { name: "EPYC", deprecated: false, others: &[("EPYC-IBPB", 2)], versions: &[
        Version { number: 1, family: 23, model: 1, stepping: 2, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x209c01a9), (6, 0x2e500800), (7, 0x4003f5), (17, 0x9), (18, 0x7), (19, 0x4)] },
        Version { number: 2, family: 23, model: 1, stepping: 2, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC Processor (with IBPB)", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x209c01a9), (6, 0x2e500800), (7, 0x4003f5), (10, 0x1000), (17, 0x9), (18, 0x7), (19, 0x4)] },
        Version { number: 3, family: 23, model: 1, stepping: 2, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x209c01a9), (6, 0x2e500800), (7, 0xc003f5), (10, 0x1005), (17, 0x9), (18, 0xf), (19, 0x4)] },
        Version { number: 4, family: 23, model: 1, stepping: 2, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-v4 Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x209c01a9), (6, 0x2e500800), (7, 0xc003f5), (10, 0x1005), (17, 0x9), (18, 0xf), (19, 0x4)] },
    ] },
    Model { name: "EPYC-Genoa", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 25, model: 17, stepping: 0, levels: [0xd, 0x80000022, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-Genoa Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6da320b), (2, 0xf1bf07a9), (3, 0x415f4e), (4, 0x10), (5, 0x20), (6, 0x2e500800), (7, 0xc003f5), (10, 0x1102d205), (11, 0x145), (17, 0x12000009), (18, 0xf), (19, 0x4)] },
    ] },
    Model { name: "EPYC-Milan", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 25, model: 1, stepping: 1, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-Milan Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6da320b), (2, 0x219c07a9), (3, 0x40000c), (4, 0x10), (6, 0x2e500800), (7, 0xc003f5), (10, 0x100d205), (17, 0x10000009), (18, 0xf), (19, 0x4)] },
        Version { number: 2, family: 25, model: 1, stepping: 1, levels: [0xd, 0x80000021, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-Milan-v2 Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6da320b), (2, 0x219c07a9), (3, 0x40060c), (4, 0x10), (6, 0x2e500800), (7, 0xc003f5), (10, 0x1102d205), (11, 0x45), (17, 0x10000009), (18, 0xf), (19, 0x4)] },
    ] },
    Model { name: "EPYC-Rome", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 23, model: 49, stepping: 0, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-Rome Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x219c01a9), (3, 0x400004), (6, 0x2e500800), (7, 0xc003f5), (10, 0x9205), (17, 0x9), (18, 0xf), (19, 0x4)] },
        Version { number: 2, family: 23, model: 49, stepping: 0, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-Rome Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x219c01a9), (3, 0x400004), (6, 0x2e500800), (7, 0xc003f5), (10, 0x100d205), (17, 0x9), (18, 0xf), (19, 0x4)] },
        Version { number: 3, family: 23, model: 49, stepping: 0, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-Rome-v3 Processor", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x219c01a9), (3, 0x400004), (6, 0x2e500800), (7, 0xc003f5), (10, 0x100d205), (17, 0x9), (18, 0xf), (19, 0x4)] },
        Version { number: 4, family: 23, model: 49, stepping: 0, levels: [0xd, 0x8000001e, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD EPYC-Rome-v4 Processor (no XSAVES)", caches: true, has: &[(0, 0x78bfbff), (1, 0xf6d8320b), (2, 0x219c01a9), (3, 0x400004), (6, 0x2e500800), (7, 0xc003f5), (10, 0x100d205), (17, 0x9), (18, 0x7), (19, 0x4)] },
    ] },
    Model { name: "GraniteRapids", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 173, stepping: 0, levels: [0x20, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (GraniteRapids)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xf1bf0fb9), (3, 0x1415f4e), (4, 0xa7c14010), (5, 0x201c30), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x1f), (19, 0x4), (22, 0x100e16b), (40, 0x4000), (41, 0x20)] },
        Version { number: 2, family: 6, model: 173, stepping: 1, levels: [0x24, 0x80000008, 0x0], avx10: 1, vendor: "GenuineIntel", id: "Intel Xeon Processor (GraniteRapids)", caches: false, has: &[(0, 0xf8bfbff), (1, 0xf7fa3203), (2, 0xf1bf0fbb), (3, 0x1b415f4e), (4, 0xa7c14010), (5, 0x201c30), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x1f), (19, 0x4), (22, 0x100e16b), (40, 0x84000), (41, 0x20), (42, 0x70000)] },
    ] },
    Model { name: "Haswell", deprecated: false, others: &[("Haswell-IBRS", 3), ("Haswell-noTSX", 2), ("Haswell-noTSX-IBRS", 4)], versions: &[
        Version { number: 1, family: 6, model: 60, stepping: 4, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Haswell)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xfb9), (6, 0x28100800), (7, 0x21), (18, 0x1), (19, 0x4)] },
        Version { number: 2, family: 6, model: 60, stepping: 1, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Haswell, no TSX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x7a9), (6, 0x28100800), (7, 0x21), (18, 0x1), (19, 0x4)] },
        Version { number: 3, family: 6, model: 60, stepping: 4, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Haswell, IBRS)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xfb9), (4, 0x4000000), (6, 0x28100800), (7, 0x21), (18, 0x1), (19, 0x4)] },
        Version { number: 4, family: 6, model: 60, stepping: 1, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Haswell, no TSX, IBRS)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x7a9), (4, 0x4000000), (6, 0x28100800), (7, 0x21), (18, 0x1), (19, 0x4)] },
    ] },
    Model { name: "Icelake-Server", deprecated: false, others: &[("Icelake-Server-noTSX", 2)], versions: &[
        Version { number: 1, family: 6, model: 134, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Icelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f0fb9), (3, 0x15f4e), (4, 0x84000000), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x7), (19, 0x4)] },
        Version { number: 2, family: 6, model: 134, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Icelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f07a9), (3, 0x15f4e), (4, 0x84000000), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x7), (19, 0x4)] },
        Version { number: 3, family: 6, model: 134, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Icelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f07a9), (3, 0x15f4e), (4, 0xa4000000), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x7), (19, 0x4), (22, 0x16b)] },
        Version { number: 4, family: 6, model: 106, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Icelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xf1bf07a9), (3, 0x415f4e), (4, 0xa4000010), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x7), (19, 0x4), (22, 0x16b)] },
        Version { number: 5, family: 6, model: 106, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Icelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xf1bf07a9), (3, 0x415f4e), (4, 0xa4000010), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0xf), (19, 0x4), (22, 0x16b)] },
        Version { number: 6, family: 6, model: 106, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Icelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xf1bf07a9), (3, 0x415f4e), (4, 0xa4000010), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0xf), (19, 0x4), (22, 0x16b)] },
        Version { number: 7, family: 6, model: 106, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Icelake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xf1bf0fb9), (3, 0x415f4e), (4, 0xa4000010), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0xf), (19, 0x4), (22, 0x16b)] },
    ] },
    Model { name: "IvyBridge", deprecated: false, others: &[("IvyBridge-IBRS", 2)], versions: &[
        Version { number: 1, family: 6, model: 58, stepping: 9, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon E3-12xx v2 (Ivy Bridge)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7b82203), (2, 0x281), (6, 0x28100800), (7, 0x1), (18, 0x1), (19, 0x4)] },
        Version { number: 2, family: 6, model: 58, stepping: 9, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon E3-12xx v2 (Ivy Bridge, IBRS)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7b82203), (2, 0x281), (4, 0x4000000), (6, 0x28100800), (7, 0x1), (18, 0x1), (19, 0x4)] },
    ] },
    Model { name: "KnightsMill", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 133, stepping: 0, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Phi Processor (Knights Mill)", caches: false, has: &[(0, 0xf8bfbff), (1, 0xf7f83203), (2, 0x1c0d03a9), (3, 0x4000), (4, 0xc), (6, 0x2c100800), (7, 0x121), (18, 0x1), (19, 0x4)] },
    ] },
    Model { name: "kvm32", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 15, model: 6, stepping: 1, levels: [0x5, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Common 32-bit KVM processor", caches: false, has: &[(0, 0x78bfbff), (1, 0x80000001)] },
    ] },
    Model { name: "kvm64", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 15, model: 6, stepping: 1, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Common KVM processor", caches: false, has: &[(0, 0x78bfbff), (1, 0x80002001), (6, 0x20100800)] },
    ] },
    Model { name: "n270", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 28, stepping: 2, levels: [0xa, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel(R) Atom(TM) CPU N270   @ 1.60GHz", caches: false, has: &[(0, 0xfc9fbff), (1, 0x80400209), (6, 0x100000), (7, 0x1)] },
    ] },
    Model { name: "Nehalem", deprecated: false, others: &[("Nehalem-IBRS", 2)], versions: &[
        Version { number: 1, family: 6, model: 26, stepping: 3, levels: [0xb, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core i7 9xx (Nehalem Class Core i7)", caches: false, has: &[(0, 0x78bfbff), (1, 0x80982201), (6, 0x20100800), (7, 0x1)] },
        Version { number: 2, family: 6, model: 26, stepping: 3, levels: [0xb, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core i7 9xx (Nehalem Core i7, IBRS update)", caches: false, has: &[(0, 0x78bfbff), (1, 0x80982201), (4, 0x4000000), (6, 0x20100800), (7, 0x1)] },
    ] },
    Model { name: "Opteron_G1", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 15, model: 6, stepping: 1, levels: [0x5, 0x80000008, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD Opteron 240 (Gen 1 Class Opteron)", caches: false, has: &[(0, 0x78bfbff), (1, 0x80000001), (6, 0x20100800)] },
    ] },
    Model { name: "Opteron_G2", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 15, model: 6, stepping: 1, levels: [0x5, 0x80000008, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD Opteron 22xx (Gen 2 Class Opteron)", caches: false, has: &[(0, 0x78bfbff), (1, 0x80002001), (6, 0x20100800), (7, 0x5)] },
    ] },
    Model { name: "Opteron_G3", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 16, model: 2, stepping: 3, levels: [0x5, 0x80000008, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD Opteron 23xx (Gen 3 Class Opteron)", caches: false, has: &[(0, 0x78bfbff), (1, 0x80802009), (6, 0x28100800), (7, 0xe5)] },
    ] },
    Model { name: "Opteron_G4", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 21, model: 1, stepping: 2, levels: [0xd, 0x8000001a, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD Opteron 62xx class CPU", caches: false, has: &[(0, 0x78bfbff), (1, 0x96982203), (6, 0x2c100800), (7, 0x109e5), (17, 0x9)] },
    ] },
    Model { name: "Opteron_G5", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 21, model: 2, stepping: 0, levels: [0xd, 0x8000001a, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD Opteron 63xx class CPU", caches: false, has: &[(0, 0x78bfbff), (1, 0xb6983203), (6, 0x2c100800), (7, 0x2109e5), (17, 0x9)] },
    ] },
    Model { name: "Penryn", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 23, stepping: 3, levels: [0xa, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core 2 Duo P9xxx (Penryn Class Core 2)", caches: false, has: &[(0, 0x78bfbff), (1, 0x80082201), (6, 0x20100800), (7, 0x1)] },
    ] },
    Model { name: "pentium", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 5, model: 4, stepping: 3, levels: [0x1, 0x0, 0x0], avx10: 0, vendor: "GenuineIntel", id: "", caches: false, has: &[(0, 0x8003bf), (1, 0x80000000)] },
    ] },
    Model { name: "pentium2", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 5, stepping: 2, levels: [0x2, 0x0, 0x0], avx10: 0, vendor: "GenuineIntel", id: "", caches: false, has: &[(0, 0x183fbff), (1, 0x80000000)] },
    ] },
    Model { name: "pentium3", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 7, stepping: 3, levels: [0x3, 0x0, 0x0], avx10: 0, vendor: "GenuineIntel", id: "", caches: false, has: &[(0, 0x383fbff), (1, 0x80000000)] },
    ] },
    Model { name: "phenom", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 16, model: 2, stepping: 3, levels: [0x5, 0x8000001a, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "AMD Phenom(tm) 9550 Quad-Core Processor", caches: false, has: &[(0, 0x78bfbff), (1, 0x80802009), (6, 0xee500800), (7, 0x65), (17, 0x1)] },
    ] },
    Model { name: "qemu32", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 6, stepping: 3, levels: [0x4, 0x80000004, 0x0], avx10: 0, vendor: "GenuineIntel", id: "QEMU Virtual CPU version 2.5+", caches: false, has: &[(0, 0x781abfd), (1, 0x80000001)] },
    ] },
    Model { name: "qemu64", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 15, model: 107, stepping: 1, levels: [0xd, 0x8000000a, 0x0], avx10: 0, vendor: "AuthenticAMD", id: "QEMU Virtual CPU version 2.5+", caches: false, has: &[(0, 0x78bfbfd), (1, 0x80002001), (6, 0x20100800), (7, 0x5)] },
    ] },
    Model { name: "SandyBridge", deprecated: false, others: &[("SandyBridge-IBRS", 2)], versions: &[
        Version { number: 1, family: 6, model: 42, stepping: 1, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon E312xx (Sandy Bridge)", caches: false, has: &[(0, 0x78bfbff), (1, 0x97b82203), (6, 0x28100800), (7, 0x1), (18, 0x1), (19, 0x4)] },
        Version { number: 2, family: 6, model: 42, stepping: 1, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon E312xx (Sandy Bridge, IBRS update)", caches: false, has: &[(0, 0x78bfbff), (1, 0x97b82203), (4, 0x4000000), (6, 0x28100800), (7, 0x1), (18, 0x1), (19, 0x4)] },
    ] },
    Model { name: "SapphireRapids", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 143, stepping: 4, levels: [0x20, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (SapphireRapids)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xf1bf0fb9), (3, 0x1415f4e), (4, 0xa7c14010), (5, 0x1c30), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x1f), (19, 0x4), (22, 0x16b)] },
        Version { number: 2, family: 6, model: 143, stepping: 4, levels: [0x20, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (SapphireRapids)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xf1bf0fb9), (3, 0x1415f4e), (4, 0xa7c14010), (5, 0x1c30), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x1f), (19, 0x4), (22, 0xe16b)] },
        Version { number: 3, family: 6, model: 143, stepping: 4, levels: [0x20, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (SapphireRapids)", caches: false, has: &[(0, 0xf8bfbff), (1, 0xf7fa3203), (2, 0xf1bf0fbb), (3, 0x1b415f4e), (4, 0xa7c14010), (5, 0x1c30), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0x1f), (19, 0x4), (22, 0xe16b)] },
    ] },
    Model { name: "SierraForest", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 175, stepping: 0, levels: [0x23, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (SierraForest)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x219c07a9), (3, 0x140070c), (4, 0xa4004010), (5, 0x800890), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0xf), (19, 0x4), (22, 0x100e06b), (40, 0x30), (41, 0x20)] },
        Version { number: 2, family: 6, model: 175, stepping: 3, levels: [0x23, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (SierraForest)", caches: false, has: &[(0, 0xf8bfbff), (1, 0xf7fa3203), (2, 0x219c07ab), (3, 0x1b40070c), (4, 0xa4004010), (5, 0x4800890), (6, 0x2c100800), (7, 0x121), (10, 0x200), (18, 0xf), (19, 0x4), (22, 0xd00e06b), (40, 0x30), (41, 0x37)] },
    ] },
    Model { name: "Skylake-Client", deprecated: false, others: &[("Skylake-Client-IBRS", 2), ("Skylake-Client-noTSX-IBRS", 3)], versions: &[
        Version { number: 1, family: 6, model: 94, stepping: 3, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Skylake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c0fb9), (6, 0x28100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 2, family: 6, model: 94, stepping: 3, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Skylake, IBRS)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c0fb9), (4, 0x4000000), (6, 0x28100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 3, family: 6, model: 94, stepping: 3, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Skylake, IBRS, no TSX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c07a9), (4, 0x4000000), (6, 0x28100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 4, family: 6, model: 94, stepping: 3, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Core Processor (Skylake, IBRS, no TSX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0x1c07a9), (4, 0x4000000), (6, 0x28100800), (7, 0x121), (18, 0xf), (19, 0x4)] },
    ] },
    Model { name: "Skylake-Server", deprecated: false, others: &[("Skylake-Server-IBRS", 2), ("Skylake-Server-noTSX-IBRS", 3)], versions: &[
        Version { number: 1, family: 6, model: 85, stepping: 4, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Skylake)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd19f0fb9), (3, 0x8), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 2, family: 6, model: 85, stepping: 4, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Skylake, IBRS)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd11f0fb9), (3, 0x8), (4, 0x4000000), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 3, family: 6, model: 85, stepping: 4, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Skylake, IBRS, no TSX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd11f07a9), (3, 0x8), (4, 0x4000000), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 4, family: 6, model: 85, stepping: 4, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Skylake, IBRS, no TSX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd11f07a9), (3, 0x8), (4, 0x4000000), (6, 0x2c100800), (7, 0x121), (18, 0x7), (19, 0x4)] },
        Version { number: 5, family: 6, model: 85, stepping: 4, levels: [0xd, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Xeon Processor (Skylake, IBRS, no TSX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xf7fa3203), (2, 0xd11f07a9), (3, 0x8), (4, 0x4000000), (6, 0x2c100800), (7, 0x121), (18, 0xf), (19, 0x4)] },
    ] },
    Model { name: "Snowridge", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 6, model: 134, stepping: 1, levels: [0x1b, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Atom Processor (SnowRidge)", caches: false, has: &[(0, 0x78bfbff), (1, 0xc7f8220b), (2, 0x21944281), (3, 0x1a000104), (4, 0xe4000000), (6, 0x2c100800), (7, 0x101), (18, 0x7), (19, 0x4), (23, 0x20)] },
        Version { number: 2, family: 6, model: 134, stepping: 1, levels: [0x1b, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Atom Processor (Snowridge, no MPX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xc7f8220b), (2, 0x21940281), (3, 0x1a000104), (4, 0xe4000000), (6, 0x2c100800), (7, 0x101), (18, 0x7), (19, 0x4), (23, 0x20)] },
        Version { number: 3, family: 6, model: 134, stepping: 1, levels: [0x1b, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Atom Processor (Snowridge, no MPX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xc7f8220b), (2, 0x21940281), (3, 0x1a000104), (4, 0xe4000000), (6, 0x2c100800), (7, 0x101), (18, 0xf), (19, 0x4), (23, 0x20)] },
        Version { number: 4, family: 6, model: 134, stepping: 1, levels: [0x1b, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Intel Atom Processor (Snowridge, no MPX)", caches: false, has: &[(0, 0x78bfbff), (1, 0xc7f8220b), (2, 0x21940281), (3, 0x1a000104), (4, 0xa4000000), (6, 0x2c100800), (7, 0x101), (18, 0xf), (19, 0x4)] },
    ] },
    Model { name: "Westmere", deprecated: false, others: &[("Westmere-IBRS", 2)], versions: &[
        Version { number: 1, family: 6, model: 44, stepping: 1, levels: [0xb, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Westmere E56xx/L56xx/X56xx (Nehalem-C)", caches: false, has: &[(0, 0x78bfbff), (1, 0x82982203), (6, 0x20100800), (7, 0x1), (19, 0x4)] },
        Version { number: 2, family: 6, model: 44, stepping: 1, levels: [0xb, 0x80000008, 0x0], avx10: 0, vendor: "GenuineIntel", id: "Westmere E56xx/L56xx/X56xx (IBRS update)", caches: false, has: &[(0, 0x78bfbff), (1, 0x82982203), (4, 0x4000000), (6, 0x20100800), (7, 0x1), (19, 0x4)] },
    ] },
    Model { name: "YongFeng", deprecated: false, others: &[], versions: &[
        Version { number: 1, family: 7, model: 11, stepping: 3, levels: [0x1f, 0x80000008, 0xc0000001], avx10: 0, vendor: "CentaurHauls", id: "Zhaoxin YongFeng Processor", caches: false, has: &[(0, 0xfcbfbff), (1, 0xf7fa320b), (2, 0x201c05a9), (3, 0x40000c), (4, 0x24000000), (6, 0x2c100800), (7, 0x121), (9, 0x100), (14, 0x3dcc), (18, 0x1), (22, 0x79)] },
        Version { number: 2, family: 7, model: 91, stepping: 3, levels: [0x1f, 0x80000008, 0xc0000001], avx10: 0, vendor: "CentaurHauls", id: "Zhaoxin YongFeng Processor", caches: false, has: &[(0, 0xfcbfbff), (1, 0xf7fa320b), (2, 0x201c05a9), (3, 0x40000c), (4, 0x24000000), (6, 0x2c100800), (7, 0x121), (9, 0x100), (14, 0x3dcc), (18, 0x1), (22, 0x79)] },
    ] },
];

/// What a machine of a version, and those before it, changes: whose (empty for all), what, and how it is. The last one wins.
pub(crate) static SINCE: &[Changes] = &[
    ((9, 0), &[("", "x-amd-topoext-features-only", "false"), ("", "x-l1-cache-per-thread", "false"), ("", "guest-phys-bits", "0"), ("", "legacy-multi-node", "on")]),
    ((6, 1), &[("", "hv-version-id-build", "0x1bbc"), ("", "hv-version-id-major", "0x0006"), ("", "hv-version-id-minor", "0x0001")]),
    ((6, 0), &[("qemu64", "family", "6"), ("qemu64", "model", "6"), ("qemu64", "stepping", "3"), ("", "x-vendor-cpuid-only", "off")]),
    ((5, 1), &[("", "kvm-msi-ext-dest-id", "off")]),
    ((3, 1), &[("Opteron_G3", "rdtscp", "off"), ("Opteron_G4", "rdtscp", "off"), ("Opteron_G4", "npt", "off"), ("Opteron_G4", "nrip-save", "off"), ("Opteron_G5", "rdtscp", "off"), ("Opteron_G5", "npt", "off"), ("Opteron_G5", "nrip-save", "off"), ("EPYC", "npt", "off"), ("EPYC", "nrip-save", "off"), ("EPYC-IBPB", "npt", "off"), ("EPYC-IBPB", "nrip-save", "off"), ("Skylake-Client", "mpx", "on"), ("Skylake-Client-IBRS", "mpx", "on"), ("Skylake-Server", "mpx", "on"), ("Skylake-Server-IBRS", "mpx", "on"), ("Cascadelake-Server", "mpx", "on"), ("Icelake-Client", "mpx", "on"), ("Icelake-Server", "mpx", "on"), ("Cascadelake-Server", "stepping", "5"), ("", "x-intel-pt-auto-level", "off")]),
    ((3, 0), &[("", "x-hv-synic-kvm-only", "on"), ("Skylake-Server", "pku", "off"), ("Skylake-Server-IBRS", "pku", "off")]),
    ((2, 12), &[("", "legacy-cache", "on"), ("", "topoext", "off"), ("EPYC", "xlevel", "0x8000000a"), ("EPYC-IBPB", "xlevel", "0x8000000a")]),
    ((2, 11), &[("", "x-migrate-smi-count", "off"), ("Skylake-Server", "clflushopt", "off")]),
    ((2, 10), &[("", "x-hv-max-vps", "0x40")]),
    ((2, 8), &[("", "tcg-cpuid", "off"), ("", "vmware-cpuid-freq", "off"), ("Haswell", "stepping", "1")]),
    ((2, 7), &[("", "l3-cache", "off"), ("", "full-cpuid-auto-level", "off"), ("Opteron_G3", "family", "15"), ("Opteron_G3", "model", "6"), ("Opteron_G3", "stepping", "1")]),
    ((2, 6), &[("", "cpuid-0xb", "off"), ("", "fill-mtrr-mask", "off")]),
    ((2, 4), &[("qemu32", "model-id", "QEMU Virtual CPU version 2.4.0"), ("qemu64", "model-id", "QEMU Virtual CPU version 2.4.0"), ("athlon", "model-id", "QEMU Virtual CPU version 2.4.0"), ("Haswell", "abm", "off"), ("Haswell-noTSX", "abm", "off"), ("Broadwell", "abm", "off"), ("Broadwell-noTSX", "abm", "off"), ("host", "host-cache-info", "on"), ("", "check", "off"), ("qemu64", "sse4a", "on"), ("qemu64", "abm", "on"), ("qemu64", "popcnt", "on"), ("qemu32", "popcnt", "on"), ("Opteron_G2", "rdtscp", "on"), ("Opteron_G3", "rdtscp", "on"), ("Opteron_G4", "rdtscp", "on"), ("Opteron_G5", "rdtscp", "on")]),
];

/// What the translator of that program can give. Ours, when it is there, says its own.
pub(crate) static TRANSLATED: &[(u8, u64)] = &[(0, 0x1fcbfbfd), (1, 0xf6f8320b), (2, 0x219c43a9), (3, 0x8041020c), (4, 0x10), (5, 0x1c80), (6, 0xec500800), (7, 0x177), (10, 0x204), (17, 0x10010001), (18, 0x5), (19, 0x4), (22, 0x1d12e1ff)];
