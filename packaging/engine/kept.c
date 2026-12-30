/* What KVM does with the writes that it keeps for the program, and what each one costs. The numbers are those of the public crate kvm-bindings. */
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#define N 100000
struct zone { uint64_t at; uint32_t size, pio; };
struct entry { uint64_t at; uint32_t len, pio; uint8_t data[8]; };
struct ring { volatile uint32_t first, last; struct entry e[]; };
struct bell { uint64_t match, at; uint32_t len; int32_t fd; uint32_t flags; uint8_t pad[36]; };
static void must(int r, const char *what) { if (r < 0) { perror(what); exit(1); } }
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec / 1e9; }
static void run(const char *name, const uint8_t *code, size_t len, const struct zone *z, int bell_at, double per) {
  int kvm = open("/dev/kvm", O_RDWR), vm = ioctl(kvm, 0xAE01, 0);
  must(vm, "vm");
  uint8_t *m = mmap(0, 65536, 3, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
  memcpy(m + 0x1000, code, len);
  struct { uint32_t slot, flags; uint64_t at, size, host; } r = {0, 0, 0, 65536, (uint64_t)m};
  must(ioctl(vm, 0x4020AE46, &r), "memory");
  int page = ioctl(vm, 0xAE03, 15), eye = eventfd(0, EFD_NONBLOCK);
  struct bell b = {0, bell_at, 1, eye, 2, {0}};
  if (bell_at) must(ioctl(vm, 0x4040AE79, &b), "bell");
  if (z) must(ioctl(vm, 0x4010AE67, z), "zone");
  int cpu = ioctl(vm, 0xAE41, 0);
  must(cpu, "cpu");
  int whole = ioctl(kvm, 0xAE04, 0);
  uint32_t *s = mmap(0, whole, 3, MAP_SHARED, cpu, 0);
  struct ring *ring = (struct ring *)((uint8_t *)s + 4096 * page);
  uint8_t sregs[312];
  must(ioctl(cpu, 0x8138AE83, sregs), "sregs");
  memset(sregs, 0, 8);
  memset(sregs + 12, 0, 2);
  must(ioctl(cpu, 0x4138AE84, sregs), "sregs");
  uint64_t regs[18] = {0};
  regs[16] = 0x1000;
  regs[17] = 2;
  must(ioctl(cpu, 0x4090AE82, regs), "regs");
  long out = 0, in = 0, kept = 0, memory = 0;
  double began = now();
  alarm(20);
  for (;;) {
    must(ioctl(cpu, 0xAE80, 0), "run");
    if (z)
      while (ring->first != ring->last) {
        if (++kept <= 1 && !per) printf("    kept: %#lx, %u bytes, %#x\n", (long)ring->e[ring->first].at, ring->e[ring->first].len, ring->e[ring->first].data[0]);
        ring->first = (ring->first + 1) % ((4096 - 8) / 24);
      }
    uint32_t why = s[2];
    if (why == 2) ((uint8_t *)s)[32] ? out++ : in++;
    else if (why == 6) memory++;
    else if (why == 5) break;
    else { printf("  it came out for %u\n", why); break; }
  }
  double took = now() - began;
  uint64_t rang = 0;
  if (read(eye, &rang, 8) != 8) rang = 0;
  printf("%s: %ld writes and %ld reads of ports and %ld of memory came out, %ld were kept, the bell rang %ld times", name, out, in, memory, kept, (long)rang);
  if (per) printf(", %.2f us each turn", took / per * 1e6);
  puts("");
  fflush(stdout);
  munmap(s, whole);
  close(cpu); close(vm); close(kvm); close(eye);
}
int main(void) {
  static const uint8_t restart[] = {0xBA, 0xF9, 0x0C, 0xB0, 0x06, 0xEE, 0xF4};
  static const uint8_t pairs[] = {0x66, 0xB9, N & 255, N >> 8 & 255, N >> 16, 0, 0x66, 0xB8, 0, 0, 0, 0x80, 0xBA, 0xF8, 0x0C, 0x66, 0xEF, 0xB2, 0xFC, 0x66, 0xED, 0x66, 0x49, 0x75, 0xED, 0xF4};
  static const uint8_t screen[] = {0xB8, 0x00, 0xA0, 0x8E, 0xC0, 0x31, 0xFF, 0x66, 0xB9, N & 255, N >> 8 & 255, N >> 16, 0, 0x26, 0x88, 0x05, 0x47, 0x66, 0x49, 0x75, 0xF8, 0xF4};
  struct zone four = {0xcf8, 4, 1}, one = {0xcf8, 1, 1}, vga = {0xa0000, 0x10000, 0};
  run("a byte to 0xcf9", restart, sizeof restart, 0, 0, 0);
  run("a byte to 0xcf9, with a zone of 4 at 0xcf8", restart, sizeof restart, &four, 0, 0);
  run("the same with a bell at 0xcf9", restart, sizeof restart, &four, 0xcf9, 0);
  for (int n = 0; n < 5; n++) {
    run("0xcf8 and 0xcfc", pairs, sizeof pairs, 0, 0, N);
    run("0xcf8 and 0xcfc, kept", pairs, sizeof pairs, &four, 0, N);
    run("0xcf8 and 0xcfc, with a zone of 1", pairs, sizeof pairs, &one, 0, N);
    run("a byte of the old screen", screen, sizeof screen, 0, 0, N);
    run("a byte of the old screen, kept", screen, sizeof screen, &vga, 0, N);
  }
}
