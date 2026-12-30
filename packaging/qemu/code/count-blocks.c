/*
 * Only to count: how long translation takes, and how much of it is for code
 * that was already translated, in this start or in one before.
 */
#define COUNT_PLACES (1u << 21)

static uint64_t count_here[COUNT_PLACES], count_any[COUNT_PLACES];
static uint64_t count_past[COUNT_PLACES];
static uint64_t count_front, count_back, count_began;
static int64_t count_time;
static struct {
    uint64_t blocks, insns, ticks;
} counted[5];

/* Whether it was there. */
static bool count_put(uint64_t *set, uint64_t key, bool add)
{
    for (uint32_t k = 0, i = key >> 20; k < 64; k++, i++) {
        uint64_t *p = &set[i % COUNT_PLACES];
        uint64_t old = add ? qatomic_cmpxchg(p, 0, key) : qatomic_read(p);

        if (old == key) {
            return true;
        }
        if (!old) {
            return false;
        }
    }
    return false;
}

static uint64_t count_mix(uint64_t h, uint64_t x)
{
    h = (h ^ x) * 0x9e3779b97f4a7c15ull;
    return h ^ h >> 32;
}

static void count_block(const TranslationBlock *tb, vaddr pc,
                        const void *host_pc, uint64_t ticks)
{
    int which = 3;

    if (host_pc && tb_page_addr0(tb) != -1) {
        size_t left = -(pc | TARGET_PAGE_MASK);
        size_t size = MIN(tb->size, left);
        uint64_t h = count_mix(pc & ~TARGET_PAGE_MASK, tb->size);

        h = count_mix(h, tb->flags);
        h = count_mix(h, tb->cs_base);
        h = count_mix(h, tb_cflags(tb));
        for (size_t i = 0; i + 4 <= size; i += 4) {
            h = count_mix(h, ldl_he_p(host_pc + i));
        }
        h |= 1;
        which = count_put(count_here, count_mix(h, tb_page_addr0(tb)) | 1,
                          true) ? 1 : 0;
        if (count_put(count_any, h, true) && !which) {
            which = 2;
        }
        if (!which && count_put(count_past, h, false)) {
            qatomic_inc(&counted[4].blocks);
            qatomic_add(&counted[4].insns, tb->icount);
            qatomic_add(&counted[4].ticks, ticks);
        }
    }
    qatomic_inc(&counted[which].blocks);
    qatomic_add(&counted[which].insns, tb->icount);
    qatomic_add(&counted[which].ticks, ticks);
}

static void count_file(uint64_t *set, const char *mode)
{
    const char *path = getenv("OXHIVE_COUNT");
    g_autofree char *name = path ? g_strconcat(path, ".blocks", NULL) : NULL;
    FILE *f = name ? fopen(name, mode) : NULL;
    uint64_t key;

    if (!f) {
        return;
    }
    if (*mode == 'r') {
        while (fread(&key, sizeof(key), 1, f) == 1) {
            count_put(set, key, true);
        }
    } else {
        for (uint32_t i = 0; i < COUNT_PLACES; i++) {
            if (set[i]) {
                fwrite(&set[i], sizeof(key), 1, f);
            }
        }
    }
    fclose(f);
}

static void __attribute__((constructor)) count_start(void)
{
    count_file(count_past, "rb");
    count_began = cpu_get_host_ticks();
    count_time = g_get_monotonic_time();
}

static void __attribute__((destructor)) count_end(void)
{
    static const char * const what[] = {
        "new", "translated again, the same in the same place",
        "the same as in another place", "for one time only (not memory)",
        "of the new, known from a start before",
    };
    const char *path = getenv("OXHIVE_COUNT");
    FILE *f = path ? fopen(path, "a") : NULL;
    double took = (g_get_monotonic_time() - count_time) / 1e6;
    double tick = took / (cpu_get_host_ticks() - count_began);
    uint64_t all = 0;

    if (!f) {
        return;
    }
    fprintf(f, "\ntranslation, in %.1f s from start to end\n", took);
    for (int i = 0; i < 5; i++) {
        fprintf(f, "  %-46s %9" PRIu64 " blocks %10" PRIu64 " instructions"
                " %7.3f s\n", what[i], counted[i].blocks, counted[i].insns,
                counted[i].ticks * tick);
        all += i < 4 ? counted[i].ticks : 0;
    }
    fprintf(f, "  all %.3f s: reading ARM %.3f, optimiser, registers and"
            " writing %.3f, the rest %.3f\n", all * tick, count_front * tick,
            count_back * tick, (all - count_front - count_back) * tick);
    fclose(f);
    count_file(count_any, "wb");
}

