// Own
// What the speed of a translator is measured with: `work NAME`. Each one does a thing for some tenths of a second and writes what it gave.
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef uint64_t u64;
typedef uint32_t u32;
#define ALONE __attribute__((noinline))

static u64 loop(void) { u64 a = 1, b = 0; for (u32 i = 0; i < 200000000; i++) { a = a * 5 + i; b ^= a >> 7; if (b & 1) b += i; } return a ^ b; }
static ALONE void sort(u32 *v, long l, long r)
{
	while (l < r) {
		u32 p = v[(l + r) / 2]; long i = l, j = r;
		while (i <= j) { while (v[i] < p) i++; while (v[j] > p) j--; if (i <= j) { u32 t = v[i]; v[i++] = v[j]; v[j--] = t; } }
		if (j - l < r - i) { sort(v, l, j); l = i; } else { sort(v, i, r); r = j; }
	}
}
static u64 sorts(void) { static u32 v[1 << 20]; u64 h = 0; u32 x = 1; for (int k = 0; k < 3; k++) { for (int i = 0; i < 1 << 20; i++) v[i] = x = x * 1664525u + 1013904223u; sort(v, 0, (1 << 20) - 1); h = h * 31 + v[k * 1000]; } return h; }
static ALONE int fib(int n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
static u64 calls(void) { return fib(38); }
static u64 hash(void)
{
	u32 s[8] = {1, 2, 3, 4, 5, 6, 7, 8}, w[64];
#define R(x, n) ((x) >> (n) | (x) << (32 - (n)))
	for (u32 k = 0; k < 300000; k++) {
		for (int i = 0; i < 16; i++) w[i] = s[i & 7] + k * i;
		for (int i = 16; i < 64; i++) w[i] = w[i - 16] + w[i - 7] + (R(w[i - 15], 7) ^ R(w[i - 15], 18) ^ w[i - 15] >> 3) + (R(w[i - 2], 17) ^ R(w[i - 2], 19) ^ w[i - 2] >> 10);
		u32 a = s[0], b = s[1], c = s[2], d = s[3], e = s[4], f = s[5], g = s[6], h = s[7];
		for (int i = 0; i < 64; i++) { u32 t = h + (R(e, 6) ^ R(e, 11) ^ R(e, 25)) + ((e & f) ^ (~e & g)) + 0x428a2f98 + w[i], u = (R(a, 2) ^ R(a, 13) ^ R(a, 22)) + ((a & b) ^ (a & c) ^ (b & c)); h = g; g = f; f = e; e = d + t; d = c; c = b; b = a; a = t + u; }
		s[0] += a; s[1] += b; s[2] += c; s[3] += d; s[4] += e; s[5] += f; s[6] += g; s[7] += h;
	}
	return (u64)s[0] << 32 | s[7];
}
static u64 memory(void)
{
	enum { N = 1 << 21 }; u32 *next = malloc(N * sizeof *next); u32 x = 1, at = 0; u64 h = 0;
	for (u32 i = 0; i < N; i++) next[i] = i;
	for (u32 i = N - 1; i; i--) { x = x * 1664525u + 1013904223u; u32 j = (x >> 4) % i, t = next[i]; next[i] = next[j]; next[j] = t; }
	for (u32 i = 0; i < 6000000; i++) at = next[at], h += at;
	char *a = malloc(1 << 20), *b = malloc(1 << 20); memset(a, 3, 1 << 20);
	for (int i = 0; i < 1000; i++) { memcpy(b, a, 1 << 20); a[i] = b[i + 1] + i; }
	return h + b[77];
}
static u64 point(void)
{
	static double a[120][120], b[120][120], c[120][120]; double s = 0;
	for (int i = 0; i < 120; i++) for (int j = 0; j < 120; j++) a[i][j] = i * 0.5 + j, b[i][j] = i - j * 0.25;
	for (int k = 0; k < 40; k++) for (int i = 0; i < 120; i++) for (int j = 0; j < 120; j++) { double t = 0; for (int l = 0; l < 120; l++) t += a[i][l] * b[l][j]; c[i][j] = t; a[i][j] += t * 1e-9; }
	for (int i = 0; i < 2000000; i++) s += sin(i * 0.001) * sqrt(i);
	return (u64)(int64_t)(c[7][9] + s);
}
static u64 vector(void)
{
	static float a[4096], b[4096]; float s = 0; static unsigned char p[4096], q[4096]; u64 h = 0;
	for (int i = 0; i < 4096; i++) a[i] = i, b[i] = 1.0f / (i + 1), p[i] = i, q[i] = i * 7;
#pragma GCC unroll 1
	for (int k = 0; k < 60000; k++) {
		_Pragma("GCC ivdep") for (int i = 0; i < 4096; i++) a[i] = a[i] * 0.99f + b[i];
		_Pragma("GCC ivdep") for (int i = 0; i < 4096; i++) p[i] = (p[i] + q[i]) ^ (unsigned char)k;
	}
	for (int i = 0; i < 4096; i++) s += a[i], h += p[i];
	return h * 1000 + (u64)s;
}
static u64 text(void)
{
	char b[200]; u64 h = 0;
	for (int i = 0; i < 1000000; i++) { int n = snprintf(b, sizeof b, "%d %s %x %.3f", i, i & 1 ? "one" : "other", i * 77, i / 7.0); h = h * 31 + strlen(b) + b[n / 2] + strtol(b, 0, 10); }
	return h;
}
/* A small interpreter: jumps by a table, that nobody can guess. */
static ALONE u64 run(const unsigned char *code, u64 n)
{
	u64 a = 1, b = 2, c = n; const unsigned char *p = code;
	static void *to[] = {&&add, &&mix, &&swap, &&take, &&shift, &&again};
#define NEXT goto *to[*p++]
	NEXT;
add: a += b; NEXT;
mix: b ^= a << 3; NEXT;
swap: { u64 t = a; a = b; b = t; } NEXT;
take: a -= c; NEXT;
shift: a = a >> 1 | a << 63; NEXT;
again: if (!--c) return a ^ b; p = code; NEXT;
}
static u64 switches(void) { unsigned char c[64]; u32 x = 5; for (int i = 0; i < 63; i++) c[i] = ((x = x * 1103515245u + 12345u) >> 16) % 5; c[63] = 5; return run(c, 2500000); }

int main(int argc, char **argv)
{
	static const struct { const char *name; u64 (*what)(void); } all[] = {{"loop", loop}, {"sort", sorts}, {"call", calls}, {"hash", hash}, {"memory", memory}, {"point", point}, {"vector", vector}, {"text", text}, {"switch", switches}};
	for (unsigned i = 0; argc > 1 && i < sizeof all / sizeof *all; i++)
		if (!strcmp(all[i].name, argv[1])) { printf("%s %lx\n", argv[1], (unsigned long)all[i].what()); return 0; }
	puts("start");
	return 0;
}
