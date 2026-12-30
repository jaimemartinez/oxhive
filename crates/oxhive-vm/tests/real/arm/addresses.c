/* Proves that no address is remembered longer than ARM allows: a machine with nothing but this program, that
   changes its page tables without rest and knows what each address has to give at every moment.

   Several processes have the same addresses with different pages behind, and each one its ASID. At random it goes
   from one to another, changes what is behind an address with every instruction that ARM has to announce it,
   writes other code in the pages, makes global what was of one process and the other way, gives the ASID of one to another, and reads, writes and
   runs code there, as the kernel and as a program. Only what ARM promises is asked: an address is always broken
   and announced before it is something else. Each page has its number inside, as data and as code.

   It is done in three ways of using the tables, alone and with a second processor that remembers too:
     one kernel     only the table of the program changes, as Linux does
     two kernels    each process has also its own table for the high addresses, with things that are only its
     asid above     the same, with the ASID in the table of the high addresses

   With -DMODEL it is an ordinary program against addresses-model.h, a processor that forgets nothing it is not told
   to. That one proves the test itself: that it asks for no more than ARM promises.

   Says: A WAY PROCESSORS | WHAT | ACCESS | TIMES WRONG, the first wrong ones, and ADDRESSES at the end. */
#include <stdint.h>

typedef uint64_t u64;
typedef uint32_t u32;
#define PAN "S3_0_C4_C2_3"
#ifdef MODEL
#include "addresses-model.h"
#else
#define sysreg_write(name, v) asm volatile("msr " name ", %0" :: "r"((u64)(v)))
#define sysreg_read(name) ({ u64 v_; asm volatile("mrs %0, " name : "=r"(v_)); v_; })
#define isb() asm volatile("isb" ::: "memory")
#define dsb() asm volatile("dsb ish" ::: "memory")
#define tlbi_all(both) do { if (both) asm volatile("tlbi vmalle1is"); else asm volatile("tlbi vmalle1"); } while (0)
#define tlbi(name, both, x) do { if (both) asm volatile("tlbi " name "is, %0" :: "r"(x)); else asm volatile("tlbi " name ", %0" :: "r"(x)); } while (0)
/* rvae1, rvaae1, rvale1 and rvaale1 are 1, 3, 5 and 7. */
#define tlbi_range(op, both, x) do { if (both) asm volatile("sys #0, c8, c2, #" #op ", %0" :: "r"(x)); else asm volatile("sys #0, c8, c6, #" #op ", %0" :: "r"(x)); } while (0)
/* What was written in a page is what runs from now on. */
#define new_code(p) do { \
    for (u32 i_ = 0; i_ < 512; i_ += 2) asm volatile("dc cvau, %0" :: "r"(&(p)[i_])); \
    dsb(); \
    for (u32 i_ = 0; i_ < 512; i_ += 2) asm volatile("ic ivau, %0" :: "r"(&(p)[i_])); \
    dsb(); isb(); \
} while (0)
#define serial(c) (*(volatile u32 *)0x09000000 = (c))

extern u64 get(u64), get_as_user(u64), put(u64, u64), call(u64), call_as_user(u64), psci(u64, u64, u64, u64);
extern char vectors[], second[];
char stacks[32768] __attribute__((aligned(16)));
#endif
#define barrier_all() do { dsb(); isb(); } while (0)

#define PROCESSES 6
#define SMALL 20                /* addresses of 4 KiB in each half */
#define BLOCKS 3                /* and of 2 MiB */
#define ADDRESSES (SMALL + BLOCKS)
#define PAGES 2048              /* what may be behind them: four blocks of 2 MiB */
#define FAILS ((u64)-1)
#define LOW 0x80000000ull
#define HIGH 0xffffff8000000000ull

struct map { u32 page; uint8_t valid, global, user, fixed; };
static struct map maps[2][PROCESSES][ADDRESSES];
static u64 first_level[2][PROCESSES + 1][512] __attribute__((aligned(4096)));
static u64 middle[2][PROCESSES][512] __attribute__((aligned(4096)));
static u64 leaf[2][PROCESSES][512] __attribute__((aligned(4096)));
static u64 pages[PAGES][512] __attribute__((aligned(2 << 20)));

static const u32 asids[] = { 1, 2, 3, 0x101, 0x102, 0x8001, 0xffff, 0xff, 0x100 };
#define ASIDS (sizeof asids / sizeof *asids)
static u32 as_data[PAGES], as_code[PAGES], as_program[PAGES];   /* the number that each page says now */
static u32 asid_of[PROCESSES];
static int way, processors;

enum { READ, READ_USER, WRITE, RUN, RUN_USER, READ_PAN, ACCESSES };
static const char *const accesses[] = { "read", "read as a program", "write", "run", "run as a program", "read what is of programs" };
static const char *const ways[] = { "one kernel", "two kernels", "asid above" };
static struct cpu {
    u64 random;
    int id, now;                /* processor, and its process */
    u32 times[8][ACCESSES], wrong[8][ACCESSES];
} cpus[2];
static u64 all_times, all_wrong;
/* How each address was forgotten last, to say it when it was not. */
static struct { const char *with; u32 inside, pages; } last[2][ADDRESSES];
#ifndef SEED
#define SEED 0
#endif
static int shown;


#ifndef MODEL
/* No library here. The compiler may ask for these. */
void *memset(void *p, int c, unsigned long n) { for (char *q = p; n--;) *q++ = c; return p; }
void *memcpy(void *p, const void *s, unsigned long n) { char *q = p; for (const char *r = s; n--;) *q++ = *r++; return p; }
#endif

static void say(const char *s) { for (; *s; s++) serial(*s); }
static void number(u64 x) { char b[24], *p = b + 23; *p = 0; do *--p = '0' + x % 10; while (x /= 10); say(p); }
static void hex(u64 x) { say("0x"); for (int i = 60; i >= 0; i -= 4) { char c[2] = { "0123456789abcdef"[x >> i & 15], 0 }; say(c); } }
static void off(void) { psci(0x84000008, 0, 0, 0); for (;;); }

void stop(u64 esr, u64 elr, u64 far) {
    say("\nUNEXPECTED exception "); hex(esr); say(" at "); hex(elr); say(" for "); hex(far); say("\n");
    off();
}

static u32 any(struct cpu *c, u32 n) {
    c->random ^= c->random << 13; c->random ^= c->random >> 7; c->random ^= c->random << 17;
    return (u32)(c->random * 0x2545f4914f6cdd1dull >> 32) % n;
}

static u64 address(int high, int v) {
    u64 base = high ? HIGH : LOW;
    /* Those of 4 KiB are two by two in pages that follow each other, and some far away in the same table. */
    return v < SMALL ? base + (u64)(v < 12 ? v : 40 + v * 23) * 4096 : base + (u64)(v - SMALL + 1) * (2 << 20);
}

/* The table that a process uses for the high addresses. */
static int row(int high, int p) { return high && way == 0 ? 0 : p; }

static u64 entry(const struct map *m, int block) {
    if (!m->valid) return 0;
    return (u64)pages[m->page] | (block ? 1 : 3) | 3 << 8 | 1 << 10 | (u64)!m->global << 11 | (u64)m->user << 6 |
           (u64)m->fixed << 7 | 1ull << (m->user ? 53 : 54);
}

static volatile u64 *place(int high, int p, int v) {
    u64 a = address(high, v);
    return v < SMALL ? &leaf[high][p][a >> 12 & 511] : &middle[high][p][a >> 21 & 511];
}

/* Tells the processor, or both, to forget an address. ONLY is the process it was for, or -1 for all. */
static void forget(struct cpu *c, int high, int v, int only, int global) {
    u64 a = address(high, v);
    int block = v >= SMALL;
    u64 asid = only >= 0 ? asid_of[only] : asids[any(c, ASIDS)], page = a >> 12 & 0xfffffffffff;
    u64 span = 0;
    int both = processors > 1 || any(c, 2), k = any(c, 43);
    u32 inside = 0;
    /* Any address inside is enough, and also a range that only begins there: its last page and one more. */
    if (block) page += inside = any(c, 3) ? any(c, 512) : 511;
    else span = any(c, 3);                      /* more than what is needed is allowed */
    u64 one = page | asid << 48, range = (page & 0x1fffffffff) | span << 39 | 1ull << 46 | asid << 48;
    /* With its ASID, which does for what is global too, whatever ASID it says. */
    int named = (only >= 0 || global) && k % 2;
    const char *with = k < 4 ? "vmalle1" : k < 7 && only >= 0 ? "aside1" : k < 15 ? "va" : k < 29 ? "va, last level" : k < 36 ? "range" : "range, last level";
    last[high][v].with = with; last[high][v].inside = inside; last[high][v].pages = k < 29 ? 1 : 2 * (span + 1);
    dsb();
    if (k < 4) tlbi_all(both);
    else if (k < 7 && only >= 0) tlbi("aside1", both, asid << 48);
    else if (k < 15) { if (named) tlbi("vae1", both, one); else tlbi("vaae1", both, one); }
    else if (k < 29) { if (named) tlbi("vale1", both, one); else tlbi("vaale1", both, one); }
    else if (k < 36) { if (named) tlbi_range(1, both, range); else tlbi_range(3, both, range); }
    else { if (named) tlbi_range(5, both, range); else tlbi_range(7, both, range); }
    barrier_all();
}

static struct map invent(struct cpu *c, int v, int global) {
    struct map m = { 0 };
    m.valid = any(c, 8) != 0;
    m.global = global;
    m.user = any(c, 2);
    m.fixed = any(c, 4) == 0;
    m.page = v < SMALL ? any(c, PAGES) : any(c, PAGES / 512) * 512;
    return m;
}

/* Something else behind an address: of the process P, or of all if it was or will be global. */
static void change(struct cpu *c, int high, int p, int v) {
    int was = maps[high][0][v].global, global = any(c, 4) ? was : !was;
    int shared = high && way == 0, all = was || global || shared, valid = 0;
    p = row(high, p);
    for (int q = 0; q < PROCESSES; q++)
        if (all || q == p) { valid |= maps[high][q][v].valid; *place(high, q, v) = 0; }
    /* What was not valid is not remembered, so nothing has to be said. */
    if (valid || any(c, 2)) forget(c, high, v, all ? -1 : p, was);
    struct map m = invent(c, v, global);
    for (int q = 0; q < PROCESSES; q++)
        if (all || q == p) {
            if (!global) m = invent(c, v, 0);
            maps[high][q][v] = m;
            *place(high, q, v) = entry(&m, v >= SMALL);
        }
    barrier_all();
}

static void go_to(struct cpu *c, int p) {
    u64 low = (u64)first_level[0][p], high = (u64)first_level[1][row(1, p)], asid = (u64)asid_of[p] << 48;
    u64 no_low = (u64)first_level[0][PROCESSES], no_high = (u64)first_level[1][PROCESSES];
    c->now = p;
    /* When both tables change, in between there is an ASID that nobody uses. */
    if (way == 1) { sysreg_write("ttbr0_el1", no_low); isb(); }
    if (way == 1) { sysreg_write("ttbr1_el1", high); isb(); }
    if (way == 2) { sysreg_write("ttbr1_el1", no_high); isb(); }
    sysreg_write("ttbr0_el1", way == 2 ? low : low | asid);
    isb();
    if (way == 2) { sysreg_write("ttbr1_el1", high | asid); isb(); }
}

/* An ASID that somebody else had before. P is not in any processor. */
static void another_asid(struct cpu *c, int p) {
    u32 a;
    int used;
    do {
        a = asids[any(c, ASIDS)], used = 0;
        for (int q = 0; q < PROCESSES; q++) used |= asid_of[q] == a;
    } while (used);
    dsb();
    tlbi("aside1", processors > 1, (u64)a << 48);
    barrier_all();
    asid_of[p] = a;
}

/* Which page of a block to look at. */
static u32 some_page(struct cpu *c, int v) { return v < SMALL ? 0 : any(c, 4) ? any(c, 4) * 97 : any(c, 512); }

static void check(struct cpu *c, int high, int v, u32 inside, u32 what) {
    const struct map m = maps[high][row(high, c->now)][v];
    u32 page = m.page + inside;
    u64 a = address(high, v) + inside * 4096, want, got;
    /* For the kernel each page that is of programs is as if it were not there, or not, as it says. */
    sysreg_write(PAN, what == READ_PAN ? 1 << 22 : 0);
    isb();
    want = !m.valid ? FAILS : what == RUN ? as_code[page] : what == RUN_USER ? as_program[page] : what == WRITE ? page : as_data[page];
    switch (what) {
    case READ: got = get(a); break;
    case READ_PAN: got = get(a); if (m.user) want = FAILS; break;
    case READ_USER: got = get_as_user(a); if (!m.user) want = FAILS; break;
    case RUN: got = call(a + 0x800); if (m.user) want = FAILS; break;
    case RUN_USER: got = call_as_user(a + 0xc00); if (!m.user) want = FAILS; break;
    default: {
        u64 token = c->random | 1;
        int at = 2 + c->id;     /* each processor its own */
        got = put(a + at * 8, token);
        if (m.fixed) want = FAILS;
        /* Seen by the address that never changes: whether it went where it had to. */
        if (got != FAILS) got = want == FAILS || ((volatile u64 *)pages[page])[at] == token ? page : FAILS - 1;
    } }
    int kind = high * 4 + (v >= SMALL) * 2 + m.global;
    c->times[kind][what]++;
    if (got != want) {
        c->wrong[kind][what]++;
        if (__atomic_fetch_add(&shown, 1, __ATOMIC_RELAXED) < 12) {
            say("WRONG processor "); number(c->id); say(" process "); number(c->now); say(" "); say(accesses[what]);
            say(" "); hex(a); say(" wanted "); hex(want); say(" got "); hex(got);
            say(" in "); say(ways[way]); say(" with "); number(processors); say(", page "); number(inside);
            if (last[high][v].with) {
                say(", forgotten by "); say(last[high][v].with); say(" of page "); number(last[high][v].inside);
                say(" and "); number(last[high][v].pages - 1); say(" more");
            }
            say("\n");
        }
    }
}

/* The same place in all the ways, before and after it changes: what was not forgotten is seen only there. */
struct place { int high, v; u32 inside; };
static struct place somewhere(struct cpu *c, int v) { return (struct place){ any(c, 2), v, some_page(c, v) }; }
static void look(struct cpu *c, struct place p) {
    for (u32 n = ACCESSES, first = any(c, ACCESSES); n--;) check(c, p.high, p.v, p.inside, (first + n) % ACCESSES);
}

static void some(struct cpu *c, int n, int of, int odd) {
    while (n--) {
        if (of && any(c, 3) == 0) go_to(c, any(c, of));
        int v = any(c, ADDRESSES);
        if (odd >= 0) v = v % 2 == odd ? v : v ? v - 1 : 1;
        struct place p = somewhere(c, v);
        check(c, p.high, v, p.inside, any(c, ACCESSES));
    }
}

#define CODE(i) (0xd65f03c052800000ull | (u64)(i) << 5)       /* mov w0, #i; ret */
#define PROGRAM(i) (0xd400000152800000ull | (u64)(i) << 5)    /* mov w0, #i; svc #0 */

/* Writes part of a page again, or all: in order, backwards or jumping, as who fills memory for something else.
   Nobody else is looking. What it has of code is run right after, and it was perhaps run before. */
static void write_again(struct cpu *c) {
    /* Better one that some address has now. */
    const struct map *m = &maps[any(c, 2)][any(c, PROCESSES)][any(c, ADDRESSES)];
    u32 page = m->valid ? m->page : any(c, PAGES), from = 0, n = 512, step = 1, id = any(c, 65536);
    volatile u64 *p = pages[page];
    if (any(c, 2)) { from = any(c, 512); n = 1 + any(c, 512); }
    if (any(c, 3) == 0) step = 511;
    if (any(c, 4) == 0) step = 77;
    for (u32 i = from; n--; i = (i + step) % 512) {
        p[i] = i == 0 ? id : i == 0x100 ? CODE(id) : i == 0x180 ? PROGRAM(id) : 0xd503201fd503201full;
        if (i == 0) as_data[page] = id;
        if (i == 0x100) as_code[page] = id;
        if (i == 0x180) as_program[page] = id;
    }
    new_code(p);
}

static u32 arrived;
static void meet(void) {
    u32 round = __atomic_fetch_add(&arrived, 1, __ATOMIC_ACQ_REL) / 2;
    while (__atomic_load_n(&arrived, __ATOMIC_ACQUIRE) / 2 == round);
}

/* A program that uses a whole block, page by page, and then only a little of it. QEMU gives more places to who
   uses many, and with few of them it forgets everything for any range, so that nothing would be seen. */
static void wide(struct cpu *c) {
    struct place p = somewhere(c, SMALL + any(c, BLOCKS));
    const struct map *m = &maps[p.high][row(p.high, c->now)][p.v];
    if (!m->valid || !m->user) return;
    for (u32 i = 0; i < 512; i++) check(c, p.high, p.v, i, READ_USER);
    dsb();
    tlbi_all(0);
    barrier_all();
    look(c, p);
    change(c, p.high, c->now, p.v);
    look(c, p);
}

static void alone(struct cpu *c, u32 rounds) {
    while (rounds--) {
        some(c, 1 + any(c, 8), PROCESSES, -1);
        if (any(c, 2)) {
            struct place p = somewhere(c, any(c, 3) ? any(c, ADDRESSES) : SMALL + any(c, BLOCKS));
            look(c, p);
            change(c, p.high, any(c, 3) ? c->now : (int)any(c, PROCESSES), p.v);
            look(c, p);
        }
        if (!any(c, 32)) wide(c);
        if (!any(c, 8)) write_again(c);
        if (!any(c, 16)) another_asid(c, (c->now + 1 + any(c, PROCESSES - 1)) % PROCESSES);
    }
}

/* The first one changes half of the addresses while the second one uses the others, and then both look at all. */
static void together(struct cpu *c, u32 rounds) {
    static struct place now[5];
    static int places, stay;
    while (rounds--) {
        int odd = rounds & 1;
        go_to(c, any(c, 3));
        if (!c->id) {
            places = 1 + any(c, 5);
            stay = any(c, 2);       /* nobody goes to another process, which forgets much by itself */
            for (int i = 0; i < places; i++) {
                int v = any(c, 3) ? any(c, ADDRESSES) : SMALL + any(c, BLOCKS);
                now[i] = somewhere(c, v % 2 == odd ? v : v ? v - 1 : 1);
            }
        }
        meet();
        for (int i = 0; i < places; i++) look(c, now[i]);
        meet();
        if (c->id) some(c, 24, stay ? 0 : 3, !odd);
        else {
            for (int i = 0; i < places; i++) change(c, now[i].high, any(c, PROCESSES), now[i].v);
            if (!any(c, 4)) another_asid(c, 3 + any(c, 3));
        }
        meet();
        if (!c->id) for (int n = any(c, 3); n--;) write_again(c);
        meet();
        isb();
        for (int i = 0; i < places; i++) look(c, now[i]);
        some(c, 24, PROCESSES, -1);
        meet();
    }
}

static void set_up(void) {
    u64 tcr = 25 | 1 << 8 | 1 << 10 | 3 << 12 | 25 << 16 | (u64)(way == 2) << 22 | 1 << 24 | 1 << 26 | 3 << 28 |
              2ull << 30 | 2ull << 32 | 1ull << 36;
    sysreg_write("vbar_el1", vectors);
    sysreg_write("mair_el1", 0xff);
    sysreg_write("tcr_el1", tcr);
    sysreg_write("ttbr0_el1", first_level[0][PROCESSES]);
    sysreg_write("ttbr1_el1", first_level[1][way ? PROCESSES : 0]);
    isb();
    tlbi_all(0);
#ifndef MODEL
    asm volatile("dsb ish; ic iallu");
#endif
    barrier_all();
    sysreg_write("sctlr_el1", sysreg_read("sctlr_el1") | 1 | 1 << 2 | 1 << 12 | 1 << 23);
    isb();
}

static u32 rounds_now;
static volatile u32 second_ready;
void other(void) {
    set_up();
    second_ready = 1;
    for (;;) {
        meet();
        set_up();
        meet();
        together(&cpus[1], rounds_now);
        meet();
    }
}

void machine(void) {
    static const char *const kinds[] = { "low, of a process", "low, global", "low block, of a process", "low block, global",
                                         "high, of a process", "high, global", "high block, of a process", "high block, global" };
    struct cpu *c = &cpus[0];
    for (u32 i = 0; i < PAGES; i++) {
        pages[i][0] = as_data[i] = as_code[i] = as_program[i] = i;
        pages[i][0x100] = CODE(i);
        pages[i][0x180] = PROGRAM(i);
    }
    for (int p = 0; p <= PROCESSES; p++) {      /* This program and the serial port, the same in all. */
        first_level[0][p][0] = 1 | 1 << 2 | 1 << 10 | 3ull << 53;
        first_level[0][p][1] = 0x40000000 | 1 | 3 << 8 | 1 << 10 | 1ull << 54;
        if (p < PROCESSES)
            for (int h = 0; h < 2; h++) {
                first_level[h][p][h ? 0 : 2] = (u64)middle[h][p] | 3;
                middle[h][p][0] = (u64)leaf[h][p] | 3;
            }
    }
    cpus[0].random = 0x9e3779b97f4a7c15 + SEED * 0x632be59bd9b4e019ull; cpus[1].random = 0xd1b54a32d192ed03 + SEED * 0x9fb21c651e98df25ull; cpus[1].id = 1;
    set_up();
    say("READY\n");
    if (psci(0xc4000003, 1, (u64)second, 0)) { say("no second processor\n"); off(); }
    while (!second_ready);
    for (processors = 1; processors <= 2; processors++)
        for (way = 0; way < 3; way++) {
            for (int p = 0; p < PROCESSES; p++) asid_of[p] = asids[p];
            for (int h = 0; h < 2; h++)
                for (int v = 0; v < ADDRESSES; v++) {
                    struct map m = invent(c, v, v % 3 == 0);
                    for (int p = 0; p < PROCESSES; p++) {
                        if (!m.global) m = invent(c, v, 0);
                        maps[h][p][v] = m;
                        *place(h, p, v) = entry(&m, v >= SMALL);
                    }
                }
            for (int i = 0; i < 2; i++) { memset(cpus[i].times, 0, sizeof cpus[i].times); memset(cpus[i].wrong, 0, sizeof cpus[i].wrong); }
            rounds_now = processors > 1 ? 12000 : 80000;
            barrier_all();
            set_up();
            if (processors > 1) {
                meet();
                meet();
                together(c, rounds_now);
                meet();
            } else {
                go_to(c, 0);
                alone(c, rounds_now);
            }
            for (int k = 0; k < 8; k++)
                for (int a = 0; a < ACCESSES; a++) {
                    u32 times = cpus[0].times[k][a] + cpus[1].times[k][a], wrong = cpus[0].wrong[k][a] + cpus[1].wrong[k][a];
                    all_times += times;
                    all_wrong += wrong;
                    say("A "); say(ways[way]); say(" "); number(processors); say(" | "); say(kinds[k]); say(" | "); say(accesses[a]);
                    say(" | "); number(times); say(" "); number(wrong); say("\n");
                }
        }
    say("ADDRESSES "); number(all_times); say(" "); number(all_wrong); say("\n");
    off();
}
