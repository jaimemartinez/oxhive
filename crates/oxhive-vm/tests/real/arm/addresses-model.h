/* The processor of addresses.c as the manual of ARM allows it to be at its worst: it remembers for ever all that
   it has seen, looks ahead at addresses that nobody asked for, and forgets only what it is told. If the test
   finds something wrong here, the test is wrong. With -DBROKEN=1 to 8 it has one fault, which has to be found. */
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef BROKEN
#define BROKEN 0
#endif

static struct seen { u64 page, entry; int pages; uint16_t asid; } seen[2][8192];
static int used[2];
static u64 low_table[2], high_table[2], control[2], pan[2];
static __thread int me;
static __thread u64 luck = 88172645463325252ull;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static char vectors[1], second[1];
static u64 address(int high, int v);

static void sysreg_write_(const char *name, u64 v) {
    if (!strcmp(name, "ttbr0_el1")) low_table[me] = v;
    if (!strcmp(name, "ttbr1_el1")) high_table[me] = v;
    if (!strcmp(name, "tcr_el1")) control[me] = v;
    if (!strcmp(name, PAN)) pan[me] = v;
}
#define sysreg_write(name, v) sysreg_write_(name, (u64)(v))
#define sysreg_read(name) 0ull
#define isb() ((void)0)
#define new_code(p) dsb()
#define dsb() __atomic_thread_fence(__ATOMIC_SEQ_CST)
#define serial(c) putchar(c)

static uint16_t asid_now(void) { return (control[me] >> 22 & 1 ? high_table : low_table)[me] >> 48; }

/* What is remembered of an address, or what its tables say, which is then remembered. */
static u64 entry_of(u64 a) {
    struct seen *s = seen[me], *found = 0;
    u64 page = a >> 12;
    for (int i = 0; i < used[me]; i++)
        if (page - s[i].page < (u64)s[i].pages && (!(s[i].entry >> 11 & 1) || s[i].asid == asid_now() || BROKEN == 1)) {
            if (found && !BROKEN) { printf("CONFLICT: two entries for %llx\n", (unsigned long long)a); exit(1); }
            found = &s[i];
        }
    if (found) return found->entry;
    u64 e = (a >> 63 ? high_table : low_table)[me] & 0xfffffffff000;
    int shift = 30, pages = 1;
    for (;; shift -= 9) {
        e = ((volatile u64 *)(e & 0xfffffffff000))[a >> shift & 511];
        if (!(e & 1)) return 0;
        if (shift == 12 || !(e & 2)) break;
    }
    if (shift > 12) pages = 1 << (shift - 12);
    if (used[me] == 8192) { printf("no more places\n"); exit(1); }
    s[used[me]++] = (struct seen){ page & ~(u64)(pages - 1), e, pages, asid_now() };
    return e;
}

enum { SEE = 1, AS_USER = 2, STORE = 4, FETCH = 8 };
static u64 *reach(u64 a, int how) {
    pthread_mutex_lock(&lock);
    luck ^= luck << 13; luck ^= luck >> 7; luck ^= luck << 17;
    if (luck >> 62 == 0) entry_of(address(luck >> 8 & 1, (luck >> 16) % 23));
    u64 e = entry_of(a);
    pthread_mutex_unlock(&lock);
    int user = e >> 6 & 1, fixed = e >> 7 & 1;
    if (!e || (how & AS_USER && !user) || (how & STORE && fixed)) return 0;
    if (how & FETCH && e >> (how & AS_USER ? 54 : 53) & 1) return 0;
    if (!(how & (AS_USER | FETCH)) && user && pan[me]) return 0;
    u64 size = e & 2 ? 4096 : 2 << 20;
    return (u64 *)((e & 0xfffffffff000 & ~(size - 1)) + (a & (size - 1)));
}
static u64 get(u64 a) { u64 *p = reach(a, SEE); return p ? *p : (u64)-1; }
static u64 get_as_user(u64 a) { u64 *p = reach(a, AS_USER); return p ? *p : (u64)-1; }
static u64 put(u64 a, u64 v) { u64 *p = reach(a, STORE); if (!p) return -1; *(volatile u64 *)p = v; return 0; }
static u64 call(u64 a) { u64 *p = reach(a, FETCH); return p ? *p >> 5 & 0xffff : (u64)-1; }
static u64 call_as_user(u64 a) { u64 *p = reach(a, FETCH | AS_USER); return p ? *p >> 5 & 0xffff : (u64)-1; }

/* PAGES from PAGE, of an ASID or of any (-1). WHOLE: everything of that ASID, but not what is global. */
static void forget_(int both, u64 page, u64 pages, int asid, int whole) {
    pthread_mutex_lock(&lock);
    for (int c = 0; c < 2; c++) {
        if (c != me && (!both || BROKEN == 3)) continue;
        for (int i = 0; i < used[c]; i++) {
            struct seen *s = &seen[c][i];
            int global = !(s->entry >> 11 & 1), mine = asid < 0 || asid == s->asid;
            int here = whole || (page < s->page + s->pages && s->page < page + pages);
            if (BROKEN == 4 && !whole && page != s->page) here = 0;
            if (BROKEN == 8 && !whole && s->pages > 1 && page + pages > s->page + s->pages) here = 0;
            if (BROKEN == 6 && global && asid >= 0) here = 0;
            if (BROKEN == 7 && global && page >> 40) here = 0;
            if (here && (global ? !whole || asid < 0 : mine)) *s-- = seen[c][--used[c]], i--;
        }
    }
    pthread_mutex_unlock(&lock);
}
static void tlbi_all_(int both) { forget_(both, 0, 0, -1, 1); }
static void tlbi_(const char *name, int both, u64 x) {
    u64 page = (u64)((int64_t)(x << 20) >> 20) & 0xfffffffffffffull;
    if (!strcmp(name, "aside1")) { if (BROKEN != 2) forget_(both, 0, 0, x >> 48, 1); }
    else forget_(both, page, 1, strstr(name, "aa") ? -1 : (int)(x >> 48), 0);
}
static void tlbi_range_(int op, int both, u64 x) {
    u64 page = (u64)((int64_t)(x << 27) >> 27) & 0xfffffffffffffull;
    if (BROKEN != 5) forget_(both, page, ((x >> 39 & 31) + 1) * 2, op & 2 ? -1 : (int)(x >> 48), 0);
}
#define tlbi_all(both) tlbi_all_(both)
#define tlbi(name, both, x) tlbi_(name, both, x)
#define tlbi_range(op, both, x) tlbi_range_(op, both, x)

void other(void);
void machine(void);
static void *begin(void *x) { me = 1; luck ^= 12345; other(); return x; }
static u64 psci(u64 what, u64 a, u64 b, u64 c) {
    pthread_t t;
    (void)a, (void)b, (void)c;
    if (what == 0x84000008) { fflush(stdout); exit(0); }
    return pthread_create(&t, 0, begin, 0);
}
int main(void) { machine(); }
