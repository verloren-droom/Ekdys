/* Synthetic Linux aarch64 syscall witnesses. Never a production decoder. */
typedef unsigned long u64;
static long call(long number, long a, long b, long c, long d, long e, long f) {
    register long x8 __asm__("x8") = number;
    register long x0 __asm__("x0") = a;
    register long x1 __asm__("x1") = b;
    register long x2 __asm__("x2") = c;
    register long x3 __asm__("x3") = d;
    register long x4 __asm__("x4") = e;
    register long x5 __asm__("x5") = f;
    __asm__ volatile("svc 0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory");
    return x0;
}
static void finish(long status) { call(94, status, 0, 0, 0, 0, 0); for (;;) {} }
static char output[40000];
void start(void) {
    char mode = 0;
    if (call(63, 0, (long)&mode, 1, 0, 0, 0) != 1) finish(10);
    switch (mode) {
    case 'f': call(56, -100, (long)"/etc/passwd", 0, 0, 0, 0); break;
    case 'n': call(198, 2, 1, 0, 0, 0, 0); break;
    case 't': call(220, 17, 0, 0, 0, 0, 0); break;
    case 'x': call(221, (long)"/bin/sh", 0, 0, 0, 0, 0); break;
    case 'i': call(199, 1, 1, 0, (long)output, 0, 0); break;
    case 'm': call(279, (long)"witness", 0, 0, 0, 0, 0); break;
    case 's': call(222, 0, 4096, 7, 0x22, -1, 0); break;
    case 'p': call(167, 38, 0, 0, 0, 0, 0); break;
    case 'r': {
        u64 limit[2] = {~0UL, ~0UL};
        call(261, 0, 9, (long)limit, 0, 0, 0); break;
    }
    case 'e': {
        if (call(25, 0, 1030, 0, 0, 0, 0) != 3) finish(11);
        long status = call(281, 3, (long)"", 0, 0, 4096, 0);
        if (status != -13) finish(12); /* a socket cannot be executed */
        call(64, 1, (long)"OK", 2, 0, 0, 0); finish(0);
    }
    case 'a': {
        if (call(222, 0, 129*1024*1024, 3, 0x22, -1, 0) != -12) finish(13);
        call(64, 1, (long)"OK", 2, 0, 0, 0); finish(0);
    }
    case 'g': {
        int resource[] = {9, 0, 6, 7, 1, 4};
        u64 maximum[] = {128*1024*1024, 2, 32, 8, 0, 0};
        for (int j=0; j<6; j++) {
            u64 limits[2];
            if (call(261, 0, resource[j], 0, (long)limits, 0, 0) != 0 || limits[1] != maximum[j] || limits[0] > limits[1]) finish(14);
        }
        call(64, 1, (long)"OK", 2, 0, 0, 0); finish(0);
    }
    case 'o': call(64, 1, (long)output, sizeof(output), 0, 0, 0); finish(0);
    case 'd': call(64, 2, (long)output, 9000, 0, 0, 0); finish(0);
    case 'c': for (;;) __asm__ volatile("" ::: "memory");
    }
    /* A forbidden syscall reaching this point is an isolation failure. */
    call(64, 1, (long)"UNEXPECTED", 10, 0, 0, 0); finish(99);
}
__asm__(".global _start\n_start:\nbl start\n");
