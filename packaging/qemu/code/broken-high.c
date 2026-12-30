/* Wrong on purpose: what is above is kept, also when it was only of one process. */
void tlb_flush_low(CPUState *cpu);
void tlb_flush_low(CPUState *cpu)
{
    CPUJumpCache *jc = cpu->tb_jmp_cache;

    qemu_spin_lock(&cpu->neg.tlb.c.lock);
    for (int i = 0; i < NB_MMU_MODES; i++) {
        CPUTLBDesc *desc = &cpu->neg.tlb.d[i];
        CPUTLBDescFast *fast = &cpu->neg.tlb.f[i];

        for (size_t k = 0; k < tlb_n_entries(fast) + CPU_VTLB_SIZE; k++) {
            size_t n = tlb_n_entries(fast);
            CPUTLBEntry *e = k < n ? &fast->table[k] : &desc->vtable[k - n];

            if ((int64_t)e->addr_read >= 0 || (int64_t)e->addr_write >= 0 ||
                (int64_t)e->addr_code >= 0) {
                memset(e, -1, sizeof(*e));
                if (k < n) {
                    tlb_n_used_entries_dec(cpu, i);
                }
            }
        }
    }
    qemu_spin_unlock(&cpu->neg.tlb.c.lock);
    for (int i = 0; i < TB_JMP_CACHE_SIZE; i++) {
        if ((int64_t)jc->array[i].pc >= 0) {
            qatomic_set(&jc->array[i].tb, NULL);
        }
    }
}

