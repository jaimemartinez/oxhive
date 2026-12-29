#!/usr/bin/env python3
"""Changes that make ARM machines faster in the QEMU 10.0 of Debian, on an Intel or AMD node.

    edits.py SOURCE OUT NAME ...    changes SOURCE and leaves a patch of each NAME in OUT

They are written as "this text for that one", each found exactly once or the whole thing stops, since
the source of QEMU is not kept here. What it leaves in OUT are ordinary patches. All of this changes
QEMU and has the licence of each file it changes: GPL-2.0-or-later, or LGPL-2.1-or-later (the crypto of ARM, cputlb.c).
"""
import difflib, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))


def code(name, numbers=True):
    """Without numbers, for the table as QEMU has it, where emptying it is to write all of it."""
    text = open(f"{HERE}/code/{name}").read()
    return text if numbers else re.sub(r"\n +/\* NUMBER \*/\n.*?/\* END \*/(?=\n)", "", text, flags=re.S)


def after(text, more):
    return text, text + more


def before(text, more):
    return text, more + text


def helper(name, args, body):
    """At the start of a helper, a quick way when the processor of the node has it."""
    return after(f"void HELPER({name})({args}, uint32_t desc)\n{{\n", body)


TWO, THREE = "void *vd, void *vm", "void *vd, void *vn, void *vm"
CRYPTO, VEC, A64 = "target/arm/tcg/crypto_helper.c", "target/arm/tcg/vec_helper.c", "target/arm/tcg/translate-a64.c"
CPUINFO, DETECT = "host/include/i386/host/cpuinfo.h", "util/cpuinfo-i386.c"
RETURN_H = "DEF_HELPER_2(exception_return, void, env, i64)\n"
RETURN_C = "void HELPER(exception_return)(CPUARMState *env, uint64_t new_pc)\n"
TTBR = """static void vmsa_ttbr_write(CPUARMState *env, const ARMCPRegInfo *ri,
                            uint64_t value)
{
"""
LAST_BIT = "#define CPUINFO_PCLMUL          (1u << 19)\n"


# Which code comes after an indirect jump is kept in a table of each processor. It has 4096 places, and
# too much of an ordinary program does not fit. As many as asked for, and emptied by counting one more
# instead of writing all of them.
def table(bits):
    return {
        "accel/tcg/tb-jmp-cache.h": [
            ("#define TB_JMP_CACHE_BITS 12", f"#define TB_JMP_CACHE_BITS {bits}"),
            ("""    struct rcu_head rcu;
    struct {
        TranslationBlock *tb;
        vaddr pc;
    } array[TB_JMP_CACHE_SIZE];""", """    struct rcu_head rcu;
    /* Only the entries with the same number are valid: one more empties all. */
    uint64_t gen;
    struct {
        TranslationBlock *tb;
        vaddr pc;
        uint64_t gen;
        uint64_t unused;    /* 32 bytes, which translated code relies on */
    } array[TB_JMP_CACHE_SIZE];"""),
        ],
        "accel/tcg/translate-all.c": [
            ("""    for (int i = 0; i < TB_JMP_CACHE_SIZE; i++) {
        qatomic_set(&jc->array[i].tb, NULL);
    }
""", "    qatomic_inc(&jc->gen);\n"),
        ],
        "accel/tcg/cputlb.c": [
            ("d.len >= (TARGET_PAGE_SIZE * TB_JMP_CACHE_SIZE)", "d.len >= (TARGET_PAGE_SIZE * (TB_JMP_CACHE_SIZE / TB_JMP_PAGE_SIZE))"),
        ],
        "accel/tcg/cpu-exec.c": [
            ("""    CPUJumpCache *jc;
    uint32_t hash;
""", """    CPUJumpCache *jc;
    uint32_t hash;
    uint64_t gen;
"""),
            ("""    tb = qatomic_read(&jc->array[hash].tb);
    if (likely(tb &&
               jc->array[hash].pc == pc &&
""", """    /* Before the search, so that what is emptied meanwhile stays so. */
    gen = qatomic_read(&jc->gen);
    tb = qatomic_read(&jc->array[hash].tb);
    if (likely(tb &&
               jc->array[hash].gen == gen &&
               jc->array[hash].pc == pc &&
"""),
            ("""    jc->array[hash].pc = pc;
    qatomic_set(&jc->array[hash].tb, tb);
""", """    jc->array[hash].pc = pc;
    jc->array[hash].gen = gen;
    qatomic_set(&jc->array[hash].tb, tb);
"""),
            ("""                jc->array[h].pc = pc;
                qatomic_set(&jc->array[h].tb, tb);
""", """                jc->array[h].pc = pc;
                jc->array[h].gen = qatomic_read(&jc->gen);
                qatomic_set(&jc->array[h].tb, tb);
"""),
        ],
    }


# At the end of a block that jumps to an address, the next one is searched by the function in TEXT.
def ending(text):
    return {
        "include/tcg/tcg-op-common.h": [after("void tcg_gen_lookup_and_goto_ptr(void);\n", """
/* Goes on in code already translated, whose address somebody else has found. */
void tcg_gen_goto_ptr(TCGv_ptr ptr);
""")],
        "tcg/tcg-op.c": [before("void tcg_gen_lookup_and_goto_ptr(void)\n", """void tcg_gen_goto_ptr(TCGv_ptr ptr)
{
    tcg_gen_op1i(INDEX_op_goto_ptr, TCG_TYPE_PTR, tcgv_ptr_arg(ptr));
}

""")],
        A64: [
            after('#include "cpregs.h"\n', """#include "tcg/tcg-temp-internal.h"
#include "accel/tcg/tb-hash.h"
"""),
            before("static void gen_goto_tb(DisasContext *s, int n, int64_t diff)\n", text),
            ("""            tcg_gen_lookup_and_goto_ptr();
            s->base.is_jmp = DISAS_NORETURN;
""", """            gen_lookup_and_goto_ptr(s);
            s->base.is_jmp = DISAS_NORETURN;
"""),
            ("""            gen_a64_update_pc(dc, 4);
            /* fall through */
        case DISAS_JUMP:
            tcg_gen_lookup_and_goto_ptr();
            break;
""", """            /* What the block was translated for may have changed. */
            gen_a64_update_pc(dc, 4);
            tcg_gen_lookup_and_goto_ptr();
            break;
        case DISAS_JUMP:
            gen_lookup_and_goto_ptr(dc);
            break;
"""),
        ],
    }


def asking(numbers):
    """The same by a call that is given what this block is for: slower than inside, but it adds nothing to translate."""
    return {
        **ending(code("next-block-call.c")),
        "target/arm/tcg/helper-a64.h": [after(RETURN_H, "DEF_HELPER_FLAGS_3(next_block, TCG_CALL_NO_WG_SE, cptr, env, i64, i64)\n")],
        "target/arm/tcg/helper-a64.c": [
            after('#include "vec_internal.h"\n', '#include "accel/tcg/tb-hash.h"\n'),
            before(RETURN_C, code("next-block-helper.c", numbers)),
        ],
    }


def mixed():
    """Inside where the address comes from a register, by a call where it is only another page: those are many, and run less."""
    edits = asking(False)
    call, jump = "static void gen_lookup_and_goto_ptr(", "        case DISAS_JUMP:\n            gen_lookup_and_goto_ptr(dc);\n"
    both = code("next-block.c", False).replace(call, "static void gen_lookup_inside(") + code("next-block-call.c")
    a64 = [(old, new.replace(code("next-block-call.c"), both).replace(jump, jump.replace("_and_goto_ptr", "_inside"))) for old, new in edits[A64]]
    return {**edits, A64: a64}


def slow_write(after_it, drop):
    """In notdirty_write, which is the only one that says what is translated that its memory changes."""
    return ("        tb_invalidate_phys_range_fast(ram_addr, size, retaddr);\n", drop + "        tb_invalidate_phys_range_fast(ram_addr, size, retaddr);\n" + after_it)


NOTDIRTY = "static void notdirty_write(CPUState *cpu, vaddr mem_vaddr, unsigned size,\n"
EDITS = {
    "jump-cache": table(14),
    "jump-cache-13": table(13),
    "jump-cache-12": table(12),
    # That table is looked up in the translated code itself, with the same checks. The first needs one of
    # those before, and the second is for the table as it comes. The other two, by a call.
    "next-block": ending(code("next-block.c")),
    "next-block-plain": ending(code("next-block.c", False)),
    "next-block-call": asking(True),
    "next-block-call-plain": asking(False),
    "next-block-mixed": mixed(),
    # Memory with old code that is filled with something else.
    "whole-page": {"accel/tcg/cputlb.c": [
        before(NOTDIRTY, code("whole-page.c")),
        slow_write("", """        if (drop_whole_page(ram_addr & TARGET_PAGE_MASK)) {
            /* WHOLE */
            ram_addr_t first = ram_addr & TARGET_PAGE_MASK;

            tb_invalidate_phys_range_fast(first, TARGET_PAGE_SIZE, retaddr);
        } else
"""),
    ]},
    # Only to count: the first over whole-page, the second over QEMU as it comes.
    "count-writes": {"accel/tcg/cputlb.c": [
        before("static bool drop_whole_page(ram_addr_t page)\n", code("count-writes.c")),
        ("        if (drop_whole_page(ram_addr & TARGET_PAGE_MASK)) {\n            /* WHOLE */\n",
         "        uint64_t began = cpu_get_host_ticks();\n\n        if (drop_whole_page(ram_addr & TARGET_PAGE_MASK)) {\n            qatomic_inc(&slow_whole);\n"),
        slow_write("        qatomic_inc(&slow_writes);\n        qatomic_add(&slow_ticks, cpu_get_host_ticks() - began);\n", ""),
    ]},
    "count-writes-plain": {"accel/tcg/cputlb.c": [
        before(NOTDIRTY, code("count-writes.c")),
        slow_write("        qatomic_inc(&slow_writes);\n        qatomic_add(&slow_ticks, cpu_get_host_ticks() - began);\n", "        uint64_t began = cpu_get_host_ticks();\n\n"),
    ]},
    # Only to prove next-block: each time, what was found is compared with the long way.
    "next-block-check": {
        A64: [("    /* CHECK */\n", "    gen_helper_next_block_check(tcg_env, e);\n")],
        "target/arm/tcg/helper-a64.h": [after(RETURN_H, "DEF_HELPER_FLAGS_2(next_block_check, TCG_CALL_NO_WG, void, env, ptr)\n")],
        "target/arm/tcg/helper-a64.c": [before(RETURN_C, code("next-block-check.c"))],
    },
    "next-block-call-check": {
        "target/arm/tcg/helper-a64.h": [after(RETURN_H, "DEF_HELPER_FLAGS_2(next_block_check, TCG_CALL_NO_WG, void, env, ptr)\n")],
        "target/arm/tcg/helper-a64.c": [
            before("/* What HELPER(lookup_tb_ptr) finds most times, with nothing else to do. */\n", code("next-block-check.c")),
            ("        /* FOUND */\n", "        HELPER(next_block_check)(env, (void *)tb->tc.ptr);\n"),
        ],
    },
    # Only to count why the next block is not found at once. They need a table with numbers and next-block-call.
    "count-jumps": {
        "accel/tcg/cpu-exec.c": [
            before("const void *HELPER(lookup_tb_ptr)(CPUArchState *env)\n{\n", code("count-jumps.c")),
            ("""    tb = tb_lookup(cpu, pc, cs_base, flags, cflags);
    if (tb == NULL) {
        return tcg_code_gen_epilogue;
""", """    count_jump(cpu, pc, cs_base, flags, cflags);
    tb = tb_lookup(cpu, pc, cs_base, flags, cflags);
    if (tb == NULL) {
        qatomic_inc(&jumps[9]);
        return tcg_code_gen_epilogue;
"""),
        ],
        "target/arm/tcg/helper-a64.c": [
            after('#include "accel/tcg/tb-hash.h"\n', "extern uint64_t jumps[];\nextern __thread bool jump_tried;\n"),
            ("        /* FOUND */\n", "        qatomic_inc(&jumps[0]);\n"),
            ("    /* NOT FOUND */\n", "    jump_tried = true;\n"),
        ],
    },
    # Only to count how much is translated, how often the same, and how long it takes.
    "count-blocks": {
        "accel/tcg/translate-all.c": [
            before("/*\n * Isolate the portion of code gen which can setjmp/longjmp.\n", code("count-blocks.c")),
            ("""    CPUState *cs = env_cpu(env);
    tcg_ctx->cpu = cs;
""", """    CPUState *cs = env_cpu(env);
    uint64_t began = cpu_get_host_ticks(), middle;
    tcg_ctx->cpu = cs;
"""),
            ("""    return tcg_gen_code(tcg_ctx, tb, pc);
""", """    middle = cpu_get_host_ticks();
    qatomic_add(&count_front, middle - began);
    ret = tcg_gen_code(tcg_ctx, tb, pc);
    qatomic_add(&count_back, cpu_get_host_ticks() - middle);
    return ret;
"""),
            ("""    int64_t ti;
    void *host_pc;
""", """    int64_t ti;
    void *host_pc;
    uint64_t began = cpu_get_host_ticks();
"""),
            ("""        assert_no_pages_locked();
        return tb;
""", """        assert_no_pages_locked();
        count_block(tb, pc, NULL, cpu_get_host_ticks() - began);
        return tb;
"""),
            after("    existing_tb = tb_link_page(tb);\n", "    count_block(tb, pc, host_pc, cpu_get_host_ticks() - began);\n"),
        ],
    },
    # Not ours: commit c885271538b47311d05e328e6ac7589c393ebffc of QEMU, "accel/tcg: Fix jump cache flush after
    # large page flush", by Richard Henderson, reviewed by Philippe Mathieu-Daude, for its issue 4873. Adapted to
    # 10.0, whose branch does not have it. LGPL-2.1-or-later, as the file it changes. When one address of a large
    # page was forgotten, the code found last in the rest of the page was kept. addresses.py sees it.
    "large-page-code": {"accel/tcg/cputlb.c": [
        ("static void tlb_flush_page_locked(CPUState *cpu, int midx, vaddr page)\n", "/* True if all of MIDX is gone. */\nstatic bool tlb_flush_page_locked(CPUState *cpu, int midx, vaddr page)\n"),
        ("""                  midx, lp_addr, lp_mask);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
    } else {
        if (tlb_flush_entry_locked(tlb_entry(cpu, midx, page), page)) {
            tlb_n_used_entries_dec(cpu, midx);
        }
        tlb_flush_vtlb_page_locked(cpu, midx, page);
    }
""", """                  midx, lp_addr, lp_mask);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
        return true;
    }
    if (tlb_flush_entry_locked(tlb_entry(cpu, midx, page), page)) {
        tlb_n_used_entries_dec(cpu, midx);
    }
    tlb_flush_vtlb_page_locked(cpu, midx, page);
    return false;
"""),
        ("""                                             uint16_t idxmap)
{
    int mmu_idx;

    assert_cpu_is_self(cpu);

    tlb_debug("page addr: """, """                                             uint16_t idxmap)
{
    bool all = false;
    int mmu_idx;

    assert_cpu_is_self(cpu);

    tlb_debug("page addr: """),
        ("            tlb_flush_page_locked(cpu, mmu_idx, addr);\n", "            all |= tlb_flush_page_locked(cpu, mmu_idx, addr);\n"),
        ("""    /*
     * Discard jump cache entries for any tb which might potentially
     * overlap the flushed page, which includes the previous.
     */
""", """    if (all) {
        tcg_flush_jmp_cache(cpu);
        return;
    }

    /*
     * Discard jump cache entries for any tb which might potentially
     * overlap the flushed page, which includes the previous.
     */
"""),
        ("static void tlb_flush_range_locked(CPUState *cpu, int midx,\n", "/* True if all of MIDX is gone. */\nstatic bool tlb_flush_range_locked(CPUState *cpu, int midx,\n"),
        ("""                  midx, addr, mask, len);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
        return;
""", """                  midx, addr, mask, len);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
        return true;
"""),
        ("""                  midx, d->large_page_addr, d->large_page_mask);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
        return;
""", """                  midx, d->large_page_addr, d->large_page_mask);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
        return true;
"""),
        ("""        tlb_flush_vtlb_page_mask_locked(cpu, midx, page, mask);
    }
}
""", """        tlb_flush_vtlb_page_mask_locked(cpu, midx, page, mask);
    }
    return false;
}
"""),
        ("""                                              TLBFlushRangeData d)
{
""", """                                              TLBFlushRangeData d)
{
    bool all = false;
"""),
        ("            tlb_flush_range_locked(cpu, mmu_idx, d.addr, d.len, d.bits);\n", "            all |= tlb_flush_range_locked(cpu, mmu_idx, d.addr, d.len, d.bits);\n"),
        ("    if (d.len >= (TARGET_PAGE_SIZE * TB_JMP_CACHE_SIZE)) {\n", "    if (all || d.len >= (TARGET_PAGE_SIZE * TB_JMP_CACHE_SIZE)) {\n"),
    ]},
    # Ours. A range that begins in a large page and ends after it was not taken for one that touches it, and the
    # rest of the page was kept. QEMU has not changed it (seen on 24 December 2026); who wrote its issue 4873
    # suspected it from reading. addresses.py sees it: 12,504 wrong of 28 million without this, 0 with it.
    "large-page-range": {"accel/tcg/cputlb.c": [
        ("""     * Because large_page_mask contains all 1's from the msb,
     * we only need to test the end of the range.
     */
    if (((addr + len - 1) & d->large_page_mask) == d->large_page_addr) {
""", """     * The range may begin, end, or be whole inside, or have it inside.
     */
    if (addr <= (d->large_page_addr | ~d->large_page_mask) &&
        addr + len - 1 >= d->large_page_addr) {
"""),
    ]},
    # Ours, over those two. A range that is long for the table empties all of it because it is quicker, not because
    # more has changed: the code of other pages is still good. But where the large pages were has to be kept, or
    # the next change in one of them would not be known to be there, with its code still remembered.
    "large-page-less": {"accel/tcg/cputlb.c": [
        ("/* True if all of MIDX is gone. */\nstatic bool tlb_flush_range_locked(", "/* True if code out of the range may have changed too. */\nstatic bool tlb_flush_range_locked("),
        after("    CPUTLBDescFast *f = &cpu->neg.tlb.f[midx];\n    vaddr mask = MAKE_64BIT_MASK(0, bits);\n", """    vaddr lp_addr = d->large_page_addr;
    vaddr lp_mask = d->large_page_mask;
    /* The range may begin, end, or be whole inside, or have it inside. */
    bool large = addr <= (lp_addr | ~lp_mask) && addr + len - 1 >= lp_addr;
"""),
        ("""                  midx, addr, mask, len);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
        return true;
""", """                  midx, addr, mask, len);
        tlb_flush_one_mmuidx_locked(cpu, midx, get_clock_realtime());
        /* The jump cache may still have code of the large pages. */
        d->large_page_addr = lp_addr;
        d->large_page_mask = lp_mask;
        return large;
"""),
        ("""     * The range may begin, end, or be whole inside, or have it inside.
     */
    if (addr <= (d->large_page_addr | ~d->large_page_mask) &&
        addr + len - 1 >= d->large_page_addr) {
""", """     */
    if (large) {
"""),
    ]},
    # Faults on purpose, those that keeping addresses for longer may bring: addresses.py has to catch each one.
    "broken-asid": {"target/arm/helper.c": [after(TTBR, """    raw_write(env, ri, value);
    return;
""")]},
    "broken-high": {
        "target/arm/helper.c": [(TTBR, """void tlb_flush_low(CPUState *cpu);
""" + TTBR + """    if (extract64(raw_read(env, ri) ^ value, 48, 16) != 0) {
        tlb_flush_low(env_cpu(env));
    }
    raw_write(env, ri, value);
    return;
""")],
        "accel/tcg/cputlb.c": [before("static void tlb_flush_by_mmuidx_async_work(CPUState *cpu, run_on_cpu_data data)\n", code("broken-high.c"))],
    },
    "broken-block": {"accel/tcg/cputlb.c": [("    if ((page & lp_mask) == lp_addr) {\n", "    if (0 && (page & lp_mask) == lp_addr) {\n")]},
    # Over large-page-less.
    "broken-less": {"accel/tcg/cputlb.c": [("        d->large_page_addr = lp_addr;\n        d->large_page_mask = lp_mask;\n", "")]},
    "broken-jump": {"accel/tcg/cputlb.c": [("""    tcg_flush_jmp_cache(cpu);

    if (to_clean == ALL_MMUIDX_BITS) {
""", """    if (to_clean == ALL_MMUIDX_BITS) {
""")]},
    # Says that nothing of the page is translated any more, without dropping it. Over whole-page.
    "broken-page": {"accel/tcg/cputlb.c": [("            tb_invalidate_phys_range_fast(first, TARGET_PAGE_SIZE, retaddr);\n",
                                            "            cpu_physical_memory_set_dirty_flag(first, DIRTY_MEMORY_CODE);\n")]},
    "broken-other": {"accel/tcg/cputlb.c": [("    flush_all_helper(src_cpu, fn, RUN_ON_CPU_HOST_INT(idxmap));\n", "")]},
    # Each access to many system registers looks for its description in a table of GLib. The last ones are
    # kept at hand. What each processor has is fixed before it starts.
    "system-registers": {
        "target/arm/cpu.h": [after("    GHashTable *cp_regs;\n", """    /* The descriptions found last, by a part of the key. */
    struct {
        const void *ri;
        uint32_t key;
    } cp_regs_last[64];
""")],
        "target/arm/tcg/op_helper.c": [
            before("const void *HELPER(access_check_cp_reg)(CPUARMState *env, uint32_t key,\n", code("system-registers.c")),
            ("""uint32_t isread)
{
    ARMCPU *cpu = env_archcpu(env);
    const ARMCPRegInfo *ri = get_arm_cp_reginfo(cpu->cp_regs, key);
""", """uint32_t isread)
{
    ARMCPU *cpu = env_archcpu(env);
    const ARMCPRegInfo *ri = find_cp_reg(cpu, key);
"""),
            ("""const void *HELPER(lookup_cp_reg)(CPUARMState *env, uint32_t key)
{
    ARMCPU *cpu = env_archcpu(env);
    const ARMCPRegInfo *ri = get_arm_cp_reginfo(cpu->cp_regs, key);
""", """const void *HELPER(lookup_cp_reg)(CPUARMState *env, uint32_t key)
{
    ARMCPU *cpu = env_archcpu(env);
    const ARMCPRegInfo *ri = find_cp_reg(cpu, key);
"""),
        ],
    },
    # SHA-256 with the instructions of the node, and AES and the product of GCM without a loop and a second
    # call for each instruction.
    "crypto": {
        CPUINFO: [after(LAST_BIT, "#define CPUINFO_SHA             (1u << 20)\n")],
        DETECT: [after("        info |= (b7 & bit_BMI2 ? CPUINFO_BMI2 : 0);\n", "        info |= (b7 & bit_SHA ? CPUINFO_SHA : 0);\n")],
        CRYPTO: [
            before("static const AESState aes_zero = { };\n", code("crypto.c")),
            *[helper(f"crypto_{n}", args, f"    if (FAST_{have}(desc)) {{\n        fast_{n}({', '.join(a.split('*')[1] for a in args.split(', '))});\n        return;\n    }}\n")
              for n, args, have in (("aese", THREE, "AES"), ("aesd", THREE, "AES"), ("aesmc", TWO, "AES"), ("aesimc", TWO, "AES"),
                                    ("sha256h", THREE, "SHA"), ("sha256h2", THREE, "SHA"), ("sha256su0", TWO, "SHA"), ("sha256su1", THREE, "SHA"))],
        ],
        VEC: [
            before("void HELPER(gvec_pmull_q)(void *vd, void *vn, void *vm, uint32_t desc)\n{\n", code("pmull.c")),
            helper("gvec_pmull_q", THREE, """#ifdef __x86_64__
    if (HAVE_CLMUL_ACCEL && simd_maxsz(desc) == 16) {
        fast_pmull_q(vd, vn, vm, simd_data(desc));
        return;
    }
#endif
"""),
        ],
    },
    # AES and the product of GCM without any call: README.md says how.
    "crypto-inside": {
        "tcg/i386/tcg-target-opc.h.inc": [after("DEF(x86_vpshrdv_vec, 1, 3, 0, TCG_OPF_VECTOR)\n", "DEF(x86_crypto_vec, 1, 2, 1, TCG_OPF_VECTOR)\n")],
        "tcg/i386/tcg-target.c.inc": [
            before("#define OPC_ANDN        (0xf2 | P_EXT38)\n", """#define OPC_AESIMC      (0xdb | P_EXT38 | P_DATA16)
#define OPC_AESENC      (0xdc | P_EXT38 | P_DATA16)
#define OPC_AESENCLAST  (0xdd | P_EXT38 | P_DATA16)
#define OPC_AESDEC      (0xde | P_EXT38 | P_DATA16)
#define OPC_AESDECLAST  (0xdf | P_EXT38 | P_DATA16)
#define OPC_PCLMULQDQ   (0x44 | P_EXT3A | P_DATA16)
"""),
            before("    case INDEX_op_x86_psrldq_vec:\n        tcg_out_vex_modrm(s, OPC_GRP14, 3, a0, a1);\n", """    case INDEX_op_x86_crypto_vec:
        switch (args[3]) {
        case X86_AESENC:
            insn = OPC_AESENC;
            goto gen_simd;
        case X86_AESENCLAST:
            insn = OPC_AESENCLAST;
            goto gen_simd;
        case X86_AESDEC:
            insn = OPC_AESDEC;
            goto gen_simd;
        case X86_AESDECLAST:
            insn = OPC_AESDECLAST;
            goto gen_simd;
        case X86_AESIMC:
            /* Only one operand: the other field has to say none. */
            insn = OPC_AESIMC;
            a1 = 0;
            goto gen_simd;
        case X86_PCLMUL_LO:
        case X86_PCLMUL_HI:
            insn = OPC_PCLMULQDQ;
            sub = args[3] == X86_PCLMUL_HI ? 0x11 : 0;
            goto gen_simd_imm8;
        default:
            g_assert_not_reached();
        }

"""),
            after("    case INDEX_op_x86_punpckh_vec:\n    case INDEX_op_x86_vpshldi_vec:\n", "    case INDEX_op_x86_crypto_vec:\n"),
        ],
        "include/tcg/tcg-op-common.h": [after("void tcg_gen_xor_vec(unsigned vece, TCGv_vec r, TCGv_vec a, TCGv_vec b);\n", """
#ifdef __x86_64__
/* One instruction of the node over 128 bits. */
enum {
    X86_AESENC, X86_AESENCLAST, X86_AESDEC, X86_AESDECLAST, X86_AESIMC,
    X86_PCLMUL_LO, X86_PCLMUL_HI,
};
bool tcg_x86_can_aes(void);
bool tcg_x86_can_pclmul(void);
void tcg_gen_x86_crypto_vec(TCGv_vec r, TCGv_vec a, TCGv_vec b, int which);
#endif
""")],
        "tcg/tcg-op-vec.c": [before("void tcg_gen_xor_vec(unsigned vece, TCGv_vec r, TCGv_vec a, TCGv_vec b)\n", """#ifdef __x86_64__
bool tcg_x86_can_aes(void)
{
    return have_avx1 && (cpuinfo & CPUINFO_AES);
}

bool tcg_x86_can_pclmul(void)
{
    return have_avx1 && (cpuinfo & CPUINFO_PCLMUL);
}

void tcg_gen_x86_crypto_vec(TCGv_vec r, TCGv_vec a, TCGv_vec b, int which)
{
    vec_gen_4(INDEX_op_x86_crypto_vec, TCG_TYPE_V128, MO_64,
              tcgv_vec_arg(r), tcgv_vec_arg(a), tcgv_vec_arg(b), which);
}
#endif

""")],
        "target/arm/tcg/translate.h": [before("} DisasContext;\n", """    /* The last AESE or AESD of this block, for an AESMC or AESIMC after it. */
    TCGv_vec aes_in;
    TCGOp *aes_op;
    TCGOp *aes_put;
    target_ulong aes_pc;
    int aes_rd;
    bool aes_dec;
""")],
        A64: [
            before("TRANS_FEAT(AESE, aa64_aes, do_gvec_op3_ool, a, 0, gen_helper_crypto_aese)\n", code("crypto-inside.c") + """static bool do_aes(DisasContext *s, arg_qrrr_e *a, bool dec,
                   gen_helper_gvec_3 *fn)
{
    return crypto_aes(s, a, dec) || do_gvec_op3_ool(s, a, 0, fn);
}

static bool do_aes_mix(DisasContext *s, arg_qrr_e *a, bool dec,
                       gen_helper_gvec_2 *fn)
{
    return crypto_mix(s, a, dec) || do_gvec_op2_ool(s, a, 0, fn);
}

"""),
            *[(f"TRANS_FEAT({n}, aa64_aes, do_gvec_op{k}_ool, a, 0, gen_helper_crypto_{n.lower()})\n", f"TRANS_FEAT({n}, aa64_aes, {f}, a, {d}, gen_helper_crypto_{n.lower()})\n")
              for n, k, f, d in (("AESE", 3, "do_aes", "false"), ("AESD", 3, "do_aes", "true"), ("AESMC", 2, "do_aes_mix", "false"), ("AESIMC", 2, "do_aes_mix", "true"))],
            ("TRANS_FEAT(PMULL_p64, aa64_pmull, do_pmull, a, gen_helper_gvec_pmull_q)\n", """static bool do_pmull_q(DisasContext *s, arg_qrrr_e *a)
{
    return crypto_pmull(s, a) || do_pmull(s, a, gen_helper_gvec_pmull_q);
}

TRANS_FEAT(PMULL_p64, aa64_pmull, do_pmull_q, a)
"""),
        ],
    },
    # Vectors of floating point: both or the four numbers at once, when none of them is special and the
    # result is not either. Else, as always.
    "float": {
        CPUINFO: [after(LAST_BIT, "#define CPUINFO_FMA             (1u << 21)\n")],
        DETECT: [after("                info |= CPUINFO_AVX1;\n", "                info |= (c & bit_FMA ? CPUINFO_FMA : 0);\n")],
        VEC: [
            before("#define DO_3OP(NAME, FUNC, TYPE) \\\n", code("float.c")),
            *[(f"DO_{kind}(gvec_{n}, {f}, {t})\n", f"DO_{kind}_FAST(gvec_{n}, {f}, {t})\n") for kind, n, f, t in (
                *(("3OP", f"f{op}_{s}", f"{t}_{op}", t) for op in ("add", "sub", "mul") for s, t in (("s", "float32"), ("d", "float64"))),
                *(("MULADD", f"vf{op}_{s}", f"{t}_{f}_f", t) for op, f in (("ma", "muladd"), ("ms", "mulsub")) for s, t in (("s", "float32"), ("d", "float64"))))],
        ],
    },
}

# What is proposed, in the order in which it goes: README.md says what each one gives. "proposal" is all of them.
BEFORE = ["large-page-code", "large-page-range", "large-page-less", "next-block-plain", "system-registers", "crypto", "float", "whole-page"]
PROPOSAL = [*BEFORE, "crypto-inside"]
# For the one that translates only programs, which has no pages of its own.
PROGRAMS = ["next-block-plain", "crypto", "crypto-inside", "float"]
SETS = {"proposal": PROPOSAL, "before": BEFORE, "programs": PROGRAMS}


def main(source, out, names):
    bad = []
    names = [n for name in names for n in SETS.get(name, [name])]
    os.makedirs(out, exist_ok=True)
    for number, name in enumerate(names, 1):
        diff = []
        for path, changes in EDITS[name].items():
            try:
                with open(f"{source}/{path}") as f:
                    was = text = f.read()
            except FileNotFoundError:
                bad.append(f"{name}: {path}: no such file")
                continue
            for old, new in changes:
                if text.count(old) != 1:
                    bad.append(f"{name}: {path}: found {text.count(old)} times:\n{old}")
                    # What looks most like it, to correct it without another round.
                    first = max(old.strip("\n").split("\n"), key=len)
                    lines = text.split("\n")
                    for l in difflib.get_close_matches(first, lines, 3, 0.6):
                        k = lines.index(l)
                        bad.append("  near: " + "\n        ".join(lines[max(0, k - 4):k + 8]))
                    continue
                text = text.replace(old, new)
            with open(f"{source}/{path}", "w") as f:
                f.write(text)
            diff += difflib.unified_diff(was.splitlines(True), text.splitlines(True), f"a/{path}", f"b/{path}")
        with open(f"{out}/{number:02}-{name}.patch", "w") as f:
            f.writelines(diff)
        print(f"===== {number:02}-{name}.patch\n{''.join(diff)}", flush=True)
    if bad:
        raise SystemExit("FAILED:\n" + "\n".join(bad))


if __name__ == "__main__":
    if len(sys.argv) < 4 or any(n not in EDITS and n not in SETS for n in sys.argv[3:]):
        raise SystemExit(f"{__doc__}\nNAME is one of: {', '.join([*SETS, *EDITS])}")
    main(sys.argv[1], sys.argv[2], sys.argv[3:])
