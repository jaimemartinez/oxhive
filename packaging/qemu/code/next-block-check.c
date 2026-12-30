void HELPER(next_block_check)(CPUARMState *env, void *found)
{
    static uint64_t checked;
    uint64_t n = qatomic_fetch_inc(&checked) + 1;
    const void *right = HELPER(lookup_tb_ptr)(env);

    if (right != found || (n & (n - 1)) == 0) {
        FILE *f = fopen("/var/tmp/next-block", "a");

        if (f) {
            fprintf(f, "%s after %" PRIu64 " at %" PRIx64 "\n",
                    right == found ? "right" : "DIFFERENT", n, env->pc);
            fclose(f);
        }
    }
}

