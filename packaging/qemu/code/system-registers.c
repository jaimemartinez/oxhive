static const ARMCPRegInfo *find_cp_reg(ARMCPU *cpu, uint32_t key)
{
    unsigned i = (key ^ key >> 3 ^ key >> 7 ^ key >> 11) %
                 ARRAY_SIZE(cpu->cp_regs_last);
    const ARMCPRegInfo *ri = cpu->cp_regs_last[i].ri;

    if (unlikely(!ri || cpu->cp_regs_last[i].key != key)) {
        ri = get_arm_cp_reginfo(cpu->cp_regs, key);
        cpu->cp_regs_last[i].key = key;
        cpu->cp_regs_last[i].ri = ri;
    }
    return ri;
}

