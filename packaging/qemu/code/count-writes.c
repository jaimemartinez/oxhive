/* Only to count the writes that go the long way, and what they cost. */
static uint64_t slow_writes, slow_ticks, slow_whole, slow_began;
static int64_t slow_time;

static void __attribute__((constructor)) count_writes_start(void)
{
    slow_began = cpu_get_host_ticks();
    slow_time = g_get_monotonic_time();
}

static void __attribute__((destructor)) count_writes_end(void)
{
    const char *path = getenv("OXHIVE_COUNT");
    FILE *f = path ? fopen(path, "a") : NULL;
    double took = (g_get_monotonic_time() - slow_time) / 1e6;

    if (f) {
        fprintf(f, "\nwrites to pages with something translated: %" PRIu64
                ", %.3f s of %.1f, whole pages dropped %" PRIu64 "\n",
                slow_writes, slow_ticks * took /
                (cpu_get_host_ticks() - slow_began), took, slow_whole);
        fclose(f);
    }
}

