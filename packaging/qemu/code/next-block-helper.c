/* What HELPER(lookup_tb_ptr) finds most times, with nothing else to do. */
const void *HELPER(next_block)(CPUARMState *env, uint64_t kind,
                               uint64_t cs_base)
{
    CPUState *cpu = env_cpu(env);
    CPUJumpCache *jc = cpu->tb_jmp_cache;
    const vaddr pc = env->pc;
    const uint32_t h = tb_jmp_cache_hash_func(pc);
    const TranslationBlock *tb = qatomic_read(&jc->array[h].tb);

    if (likely(tb && jc->array[h].pc == pc &&
               /* NUMBER */
               jc->array[h].gen == jc->gen &&
               /* END */
               tb->flags == (uint32_t)kind &&
               tb_cflags(tb) == kind >> 32 &&
               tb->cs_base == (cs_base | (uint64_t)env->btype
                                         << R_TBFLAG_A64_BTYPE_SHIFT) &&
               QTAILQ_EMPTY(&cpu->breakpoints))) {
        /* FOUND */
        return tb->tc.ptr;
    }
    /* NOT FOUND */
    return HELPER(lookup_tb_ptr)(env);
}

