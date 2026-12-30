/* Only to count. It needs jump-cache and next-block-call. */
uint64_t jumps[12];
__thread bool jump_tried;

static void count_jump(CPUState *cpu, vaddr pc, uint64_t cs_base,
                       uint32_t flags, uint32_t cflags)
{
    CPUJumpCache *jc = cpu->tb_jmp_cache;
    uint32_t h = tb_jmp_cache_hash_func(pc);
    const TranslationBlock *tb = qatomic_read(&jc->array[h].tb);
    int why = !jump_tried ? 1 :
              !tb ? 2 :
              jc->array[h].gen != jc->gen ? 3 :
              jc->array[h].pc != pc ? 4 :
              tb_cflags(tb) != cflags ? 5 :
              tb->flags != flags ? 6 :
              tb->cs_base != cs_base ? 7 : 8;

    jump_tried = false;
    qatomic_inc(&jumps[why]);
}

static void __attribute__((destructor)) tell_jumps(void)
{
    static const char * const what[ARRAY_SIZE(jumps)] = {
        "found at once", "asked by other code", "place empty or its page flushed",
        "table emptied", "another address there", "other cflags", "other flags",
        "other cs_base", "it was right (another thread or breakpoints)",
        "after all of these, never translated",
    };
    const char *path = getenv("OXHIVE_COUNT");
    FILE *f = path ? fopen(path, "a") : NULL;
    uint64_t all = 0;

    if (!f) {
        return;
    }
    for (int i = 0; i < 9; i++) {
        all += jumps[i];
    }
    fprintf(f, "\nsearches of the next block: %" PRIu64 "\n", all);
    for (int i = 0; i < 10; i++) {
        fprintf(f, "  %-46s %12" PRIu64 " %6.2f%%\n", what[i], jumps[i],
                100.0 * jumps[i] / (all ? all : 1));
    }
    fclose(f);
}

