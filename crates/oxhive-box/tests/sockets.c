/* What a container gets when it opens a socket. The tests put it in an image.
 *   sockets FAMILY KIND PROTOCOL...   the error of each one, 0 if it opens
 *   sockets old                       the same with the call that programs of 32 bits use, for UDP-Lite
 *   sockets ping FAMILY ADDRESS       asks for an echo as a program without privileges does
 *   sockets many ADDRESS COUNT        that many UDP connections at once, and waits
 */
#include <arpa/inet.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#if defined(__x86_64__)
static unsigned call[3] = { AF_INET, SOCK_DGRAM, IPPROTO_UDPLITE };
#endif

int main(int n, char **a) {
    if (n == 2 && !strcmp(a[1], "old")) {
#if defined(__x86_64__)
        long r;
        __asm__ volatile("int $0x80" : "=a"(r) : "a"(102), "b"(1), "c"(call) : "memory", "r8", "r9", "r10", "r11");
        printf("old %ld\n", r < 0 ? -(long)(int)r : 0);
#endif
        return 0;
    }
    if (n == 4 && !strcmp(a[1], "ping")) {
        int six = atoi(a[2]) == AF_INET6;
        struct sockaddr_in6 b = { .sin6_family = AF_INET6 };
        struct sockaddr_in c = { .sin_family = AF_INET };
        inet_pton(atoi(a[2]), a[3], six ? (void *)&b.sin6_addr : (void *)&c.sin_addr);
        unsigned char ask[8] = { six ? 128 : 8 }, answer[100] = { 0 };
        struct timeval wait = { .tv_sec = 3 };
        int s = socket(atoi(a[2]), SOCK_DGRAM, six ? IPPROTO_ICMPV6 : IPPROTO_ICMP);
        setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &wait, sizeof wait);
        if (sendto(s, ask, sizeof ask, 0, six ? (void *)&b : (void *)&c, six ? sizeof b : sizeof c) < 0 || recv(s, answer, sizeof answer, 0) < 8) {
            perror("ping");
            return 1;
        }
        return answer[0] == (six ? 129 : 0) ? 0 : 1;
    }
    if (n == 4 && !strcmp(a[1], "many")) {
        struct sockaddr_in to = { .sin_family = AF_INET, .sin_port = htons(9) };
        inet_pton(AF_INET, a[2], &to.sin_addr);
        int sent = 0;
        for (int i = atoi(a[3]); i > 0; i--) {
            int s = socket(AF_INET, SOCK_DGRAM, 0);
            if (s >= 0 && !connect(s, (void *)&to, sizeof to) && send(s, "x", 1, 0) == 1) sent++;
        }
        printf("sent %d\n", sent);
        fflush(stdout);
        sleep(1);
        return 0;
    }
    for (int i = 1; i + 2 < n; i += 3) {
        int s = socket(atoi(a[i]), atoi(a[i + 1]), atoi(a[i + 2]));
        printf("%s %s %s = %d\n", a[i], a[i + 1], a[i + 2], s < 0 ? errno : 0);
        if (s >= 0) close(s);
    }
    return 0;
}
