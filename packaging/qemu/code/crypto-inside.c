/*
 * AES and the product of GCM written in the translated code itself, with the
 * same instructions of the node, instead of a call for each one. An AESE and
 * the AESMC of the same register that follows it are one instruction there.
 */
#ifdef __x86_64__
static TCGv_vec crypto_get(DisasContext *s, int reg)
{
    TCGv_vec t = tcg_temp_new_vec(TCG_TYPE_V128);

    tcg_gen_ld_vec(t, tcg_env, vec_full_reg_offset(s, reg));
    return t;
}

static void crypto_put(DisasContext *s, int reg, TCGv_vec t)
{
    tcg_gen_st_vec(t, tcg_env, vec_full_reg_offset(s, reg));
}

static bool crypto_aes(DisasContext *s, arg_qrrr_e *a, bool dec)
{
    TCGv_vec t, r;

    if (!tcg_x86_can_aes()) {
        return false;
    }
    if (!fp_access_check(s)) {
        return true;
    }
    t = crypto_get(s, a->rn);
    tcg_gen_xor_vec(MO_64, t, t, crypto_get(s, a->rm));
    r = tcg_temp_new_vec(TCG_TYPE_V128);
    tcg_gen_x86_crypto_vec(r, t, tcg_constant_vec(TCG_TYPE_V128, MO_64, 0),
                           dec ? X86_AESDECLAST : X86_AESENCLAST);
    s->aes_op = tcg_last_op();
    crypto_put(s, a->rd, r);
    s->aes_put = tcg_last_op();
    s->aes_in = t;
    s->aes_rd = a->rd;
    s->aes_dec = dec;
    s->aes_pc = s->pc_curr;
    clear_vec_high(s, true, a->rd);
    return true;
}

static bool crypto_mix(DisasContext *s, arg_qrr_e *a, bool dec)
{
    TCGv_vec zero, r, t;

    if (!tcg_x86_can_aes()) {
        return false;
    }
    if (!fp_access_check(s)) {
        return true;
    }
    zero = tcg_constant_vec(TCG_TYPE_V128, MO_64, 0);
    r = tcg_temp_new_vec(TCG_TYPE_V128);
    if (s->aes_put && s->pc_curr == s->aes_pc + 4 && s->aes_rd == a->rn &&
        s->aes_dec == dec) {
        tcg_gen_x86_crypto_vec(r, s->aes_in, zero,
                               dec ? X86_AESDEC : X86_AESENC);
        /* Nobody can look between the two: what the first left is not needed. */
        if (a->rd == a->rn && !s->base.plugin_enabled) {
            tcg_op_remove(tcg_ctx, s->aes_put);
            tcg_op_remove(tcg_ctx, s->aes_op);
        }
    } else {
        t = crypto_get(s, a->rn);
        if (dec) {
            tcg_gen_x86_crypto_vec(r, t, t, X86_AESIMC);
        } else {
            tcg_gen_x86_crypto_vec(t, t, zero, X86_AESDECLAST);
            tcg_gen_x86_crypto_vec(r, t, zero, X86_AESENC);
        }
    }
    s->aes_put = NULL;
    crypto_put(s, a->rd, r);
    clear_vec_high(s, true, a->rd);
    return true;
}

static bool crypto_pmull(DisasContext *s, arg_qrrr_e *a)
{
    TCGv_vec r;

    if (!tcg_x86_can_pclmul()) {
        return false;
    }
    if (!fp_access_check(s)) {
        return true;
    }
    r = tcg_temp_new_vec(TCG_TYPE_V128);
    /* The Q field specifies lo/hi half input for these insns.  */
    tcg_gen_x86_crypto_vec(r, crypto_get(s, a->rn), crypto_get(s, a->rm),
                           a->q ? X86_PCLMUL_HI : X86_PCLMUL_LO);
    crypto_put(s, a->rd, r);
    clear_vec_high(s, true, a->rd);
    return true;
}
#else
#define crypto_aes(s, a, dec)   false
#define crypto_mix(s, a, dec)   false
#define crypto_pmull(s, a)      false
#endif

