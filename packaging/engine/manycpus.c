// Whether the KVM of a computer refuses processors that are well: many N TIMES CHIP MORE. No engine takes part.
// N processors of one machine start at the same moment at their first instruction. CHIP: 0 interrupts outside the kernel, 1 in it, 2 split. MORE: entries of each one after the first.
// Build: cc -O2 -pthread -o many manycpus.c. An "error 0x7" is the fault for which bios-tables-test fails in some runners: see TESTS.md.
#include <fcntl.h>
#include <linux/kvm.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>
static int vm, size, chip, late; static pthread_barrier_t gate; static atomic_int well, refused, other; static struct kvm_cpuid2 *ids; static _Atomic unsigned long long why;
static void *one(void *n)
{
    int f = ioctl(vm, KVM_CREATE_VCPU, (long)n);
    if (f < 0) { perror("vcpu"); exit(2); }
    struct kvm_run *r = mmap(0, size, PROT_READ | PROT_WRITE, MAP_SHARED, f, 0);
    struct kvm_sregs s; struct kvm_regs g = {.rflags = 2};
    ioctl(f, KVM_SET_CPUID2, ids);
    if (chip) { struct kvm_mp_state r0 = {KVM_MP_STATE_RUNNABLE}; ioctl(f, KVM_SET_MP_STATE, &r0); }
    ioctl(f, KVM_GET_SREGS, &s); s.cs.selector = 0x1000; s.cs.base = 0x10000; ioctl(f, KVM_SET_SREGS, &s); ioctl(f, KVM_SET_REGS, &g);
    pthread_barrier_wait(&gate);
    if (ioctl(f, KVM_RUN, 0) < 0) other++;
    else if (r->exit_reason == KVM_EXIT_IO) { well++; for (int k = 0; k < late; k++) { if (ioctl(f, KVM_RUN, 0) < 0) other++; else if (r->exit_reason == KVM_EXIT_FAIL_ENTRY) { refused++; why = r->fail_entry.hardware_entry_failure_reason; break; } } }
    else if (r->exit_reason == KVM_EXIT_FAIL_ENTRY) { refused++; why = r->fail_entry.hardware_entry_failure_reason; }
    else other++;
    munmap(r, size); close(f); return 0;
}
int main(int c, char **v)
{
    chip = atoi(v[3]); late = atoi(v[4]);
    int n = atoi(v[1]), times = atoi(v[2]), kvm = open("/dev/kvm", O_RDWR), bad = 0;
    size = ioctl(kvm, KVM_GET_VCPU_MMAP_SIZE, 0);
    ids = calloc(1, sizeof *ids + 256 * sizeof ids->entries[0]); ids->nent = 256; ioctl(kvm, KVM_GET_SUPPORTED_CPUID, ids);
    for (int t = 0; t < times; t++) {
        vm = ioctl(kvm, KVM_CREATE_VM, 0);
        ioctl(vm, KVM_SET_TSS_ADDR, 0xfffbd000);
        if (chip == 1 && ioctl(vm, KVM_CREATE_IRQCHIP, 0)) { perror("irqchip"); return 2; }
        struct kvm_enable_cap split = {.cap = KVM_CAP_SPLIT_IRQCHIP, .args = {24}};
        if (chip == 2 && ioctl(vm, KVM_ENABLE_CAP, &split)) { perror("split"); return 2; }
        unsigned char *m = mmap(0, 1 << 20, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
        memcpy(m + 0x10000, "\xe6\x80\xeb\xfc", 4);
        struct kvm_userspace_memory_region a = {.memory_size = 1 << 20, .userspace_addr = (long)m};
        ioctl(vm, KVM_SET_USER_MEMORY_REGION, &a);
        pthread_t p[512]; int before = refused; pthread_barrier_init(&gate, 0, n);
        for (long i = 0; i < n; i++) pthread_create(&p[i], 0, one, (void *)i);
        for (int i = 0; i < n; i++) pthread_join(p[i], 0);
        bad += refused != before; munmap(m, 1 << 20); close(vm);
    }
    printf("interrupts %s, %d more entries each: ", chip == 0 ? "outside" : chip == 1 ? "in the kernel" : "split", late);
    printf("%d processors, %d machines: %d machines with a refused entry; entries: %d well, %d refused (error %#llx), %d other\n", n, times, bad, well, refused, why, other);
}
