/*
 * Asks for the next block with what this one was translated for, instead of
 * working it out again. Only for the end of a block that has changed nothing
 * but the PC and BTYPE of that.
 */
static void gen_lookup_and_goto_ptr(DisasContext *s)
{
#ifndef CONFIG_USER_ONLY
    const TranslationBlock *tb = s->base.tb;
    const uint32_t cflags = tb_cflags(tb);

    /* Any other flag is for this block alone, or for somebody who looks on. */
    if (!s->ss_active && !s->base.plugin_enabled &&
        !(cflags & ~(CF_PARALLEL | CF_PCREL | CF_CLUSTER_MASK)) &&
        !qemu_loglevel_mask(CPU_LOG_TB_CPU | CPU_LOG_EXEC)) {
        TCGv_ptr next = tcg_temp_ebb_new_ptr();

        gen_helper_next_block(next, tcg_env,
            tcg_constant_i64((uint64_t)cflags << 32 | tb->flags),
            tcg_constant_i64(tb->cs_base &
                             ~(uint64_t)R_TBFLAG_A64_BTYPE_MASK));
        tcg_gen_goto_ptr(next);
        return;
    }
#endif
    tcg_gen_lookup_and_goto_ptr();
}

