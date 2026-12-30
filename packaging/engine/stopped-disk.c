/* Fills a disk from inside of a guest and reads it back:
 *     stopped-disk DEVICE MIB
 * Eight at once write each one its part, whole requests of 512 KiB: some from one buffer, and most from 128 pages that are not together, so that the controller gets a list. Each word says where it is. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <unistd.h>

#define PAGE 4096
#define PAGES 128
#define ONE (PAGE * PAGES)
#define MANY 8

static uint64_t word(uint64_t at) { return (at + 1) * 0x9e3779b97f4a7c15u; }

int main(int n, char **a)
{
    int fd = n == 3 ? open(a[1], O_RDWR | O_DIRECT) : -1;
    if (fd < 0) return perror("open"), 2;
    uint64_t each = strtoull(a[2], 0, 0) * 1048576 / MANY / ONE;
    unsigned char *all;
    if (!each || posix_memalign((void **)&all, ONE, 2 * ONE)) return 2;
    struct iovec v[PAGES];
    /* From the last one to the first, and one yes and one no: no two are together. */
    for (int k = 0; k < PAGES; k++) v[k] = (struct iovec){all + (2 * PAGES - 1 - 2 * k) * PAGE, PAGE};
    for (int p = 0; p < MANY; p++) {
        if (fork()) continue;
        int bad = 0;
        for (uint64_t i = 0; i < each; i++) {
            uint64_t at = (p * each + i) * ONE;
            int whole = i % 4 == 3;
            for (int k = 0; k < PAGES; k++) {
                uint64_t *w = whole ? (void *)(all + k * PAGE) : v[k].iov_base;
                for (int j = 0; j < PAGE / 8; j++) w[j] = word(at + k * PAGE + j * 8);
            }
            ssize_t did = whole ? pwrite(fd, all, ONE, at) : pwritev(fd, v, PAGES, at);
            if (did != ONE) printf("write at %llu: %zd %s\n", (unsigned long long)at, did, strerror(errno)), bad = 1;
        }
        fflush(stdout);
        _exit(bad);
    }
    int bad = 0, how;
    while (wait(&how) > 0) bad += how != 0;
    if (fsync(fd)) perror("fsync"), bad++;
    unsigned long long wrong = 0;
    for (uint64_t i = 0; i < each * MANY; i++) {
        ssize_t did = i % 4 == 3 ? pread(fd, all, ONE, i * ONE) : preadv(fd, v, PAGES, i * ONE);
        if (did != ONE) { printf("read at %llu: %zd %s\n", (unsigned long long)(i * ONE), did, strerror(errno)); bad++; continue; }
        for (int k = 0; k < PAGES; k++) {
            uint64_t *w = i % 4 == 3 ? (void *)(all + k * PAGE) : v[k].iov_base;
            for (int j = 0; j < PAGE / 8; j++) wrong += w[j] != word(i * ONE + k * PAGE + j * 8);
        }
    }
    printf("errors %d, words that are not right %llu\n", bad, wrong);
    return 0;
}
