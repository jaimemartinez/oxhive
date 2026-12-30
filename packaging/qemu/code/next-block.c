/*
 * What HELPER(lookup_tb_ptr) does when the table of the processor has the next
 * block, without leaving translated code. Only for the end of a block that has
 * changed nothing but the PC and BTYPE of what a block is translated for.
 */
static void gen_lookup_and_goto_ptr(DisasContext *s)
{
    const TranslationBlock *tb = s->base.tb;
    const uint32_t cflags = tb_cflags(tb);
    const intptr_t cpu = (intptr_t)offsetof(ArchCPU, parent_obj)
                       - (intptr_t)offsetof(ArchCPU, env);

    QEMU_BUILD_BUG_ON(sizeof(((CPUJumpCache *)0)->array[0]) != 16 &&
                      sizeof(((CPUJumpCache *)0)->array[0]) != 32);
    QEMU_BUILD_BUG_ON(offsetof(TranslationBlock, cflags) !=
                      offsetof(TranslationBlock, flags) + 4);

    /* Any other flag is for this block alone, or for somebody who looks on. */
    if (TCG_TARGET_REG_BITS == 64 && !HOST_BIG_ENDIAN && !s->ss_active &&
        !s->base.plugin_enabled &&
        !(cflags & ~(CF_PARALLEL | CF_PCREL | CF_CLUSTER_MASK)) &&
        !qemu_loglevel_mask(CPU_LOG_TB_CPU | CPU_LOG_EXEC)) {
        const uint64_t cs_base =
            tb->cs_base & ~(uint64_t)R_TBFLAG_A64_BTYPE_MASK;
        TCGLabel *slow = gen_new_label();
        TCGv_ptr jc = tcg_temp_ebb_new_ptr();
        TCGv_ptr e = tcg_temp_ebb_new_ptr();
        TCGv_i64 t = tcg_temp_ebb_new_i64();
        TCGv_i64 u = tcg_temp_ebb_new_i64();
        TCGv_i64 bad = tcg_temp_ebb_new_i64();

        /* tb_jmp_cache_hash_func */
        tcg_gen_ld_ptr(jc, tcg_env, cpu + offsetof(CPUState, tb_jmp_cache));
#ifdef CONFIG_USER_ONLY
        tcg_gen_shri_i64(t, cpu_pc, TB_JMP_CACHE_BITS);
        tcg_gen_xor_i64(t, t, cpu_pc);
        tcg_gen_andi_i64(t, t, TB_JMP_CACHE_SIZE - 1);
#else
        const int shift = TARGET_PAGE_BITS - TB_JMP_PAGE_BITS;

        tcg_gen_shri_i64(t, cpu_pc, shift);
        tcg_gen_xor_i64(t, t, cpu_pc);
        tcg_gen_shri_i64(u, t, shift);
        tcg_gen_andi_i64(u, u, TB_JMP_PAGE_MASK);
        tcg_gen_andi_i64(t, t, TB_JMP_ADDR_MASK);
        tcg_gen_or_i64(t, t, u);
#endif
        tcg_gen_shli_i64(t, t, ctz32(sizeof(((CPUJumpCache *)0)->array[0])));
        tcg_gen_trunc_i64_ptr(e, t);
        tcg_gen_add_ptr(e, jc, e);

        /* The same address, not emptied since, and no breakpoints at all. */
        tcg_gen_ld_i64(bad, e, offsetof(CPUJumpCache, array[0].pc));
        tcg_gen_xor_i64(bad, bad, cpu_pc);
        /* NUMBER */
        tcg_gen_ld_i64(t, jc, offsetof(CPUJumpCache, gen));
        tcg_gen_ld_i64(u, e, offsetof(CPUJumpCache, array[0].gen));
        tcg_gen_xor_i64(t, t, u);
        tcg_gen_or_i64(bad, bad, t);
        /* END */
        tcg_gen_ld_i64(t, tcg_env, cpu + offsetof(CPUState, breakpoints));
        tcg_gen_or_i64(bad, bad, t);
        tcg_gen_brcondi_i64(TCG_COND_NE, bad, 0, slow);
        tcg_gen_ld_ptr(e, e, offsetof(CPUJumpCache, array[0].tb));
        tcg_gen_brcondi_ptr(TCG_COND_EQ, e, 0, slow);

        /* Translated for the same: flags, cflags and cs_base. */
        tcg_gen_ld_i64(bad, e, offsetof(TranslationBlock, flags));
        tcg_gen_xori_i64(bad, bad, (uint64_t)cflags << 32 | tb->flags);
        tcg_gen_ld_i64(t, e, offsetof(TranslationBlock, cs_base));
        tcg_gen_xori_i64(t, t, cs_base);
        if (dc_isar_feature(aa64_bti, s)) {
            tcg_gen_ld32u_i64(u, tcg_env, offsetof(CPUARMState, btype));
            tcg_gen_shli_i64(u, u, R_TBFLAG_A64_BTYPE_SHIFT);
            tcg_gen_xor_i64(t, t, u);
        }
        tcg_gen_or_i64(bad, bad, t);
        tcg_gen_brcondi_i64(TCG_COND_NE, bad, 0, slow);

        tcg_gen_ld_ptr(e, e, offsetof(TranslationBlock, tc.ptr));
    /* CHECK */
        tcg_gen_goto_ptr(e);

        tcg_temp_free_i64(bad);
        tcg_temp_free_i64(u);
        tcg_temp_free_i64(t);
        tcg_temp_free_ptr(e);
        tcg_temp_free_ptr(jc);
        gen_set_label(slow);
    }
    tcg_gen_lookup_and_goto_ptr();
}

