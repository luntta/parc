// Linux x86-64: both implementations are private, statically linked to whisper/ggml.
// execv preserves the PID for cancellation; never search the launch directory or PATH.
#include <cpuid.h>
#include <limits.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

// The x86-64-v3 level as __builtin_cpu_supports("x86-64-v3") checks it, read from
// CPUID here: that name needs GCC 12, and Ubuntu 22.04 (Desktop CI) has GCC 11.
static int x86_64_v3(void) {
    unsigned a, b, c, d, xcr0, xcr0_high;
    // Leaf 1 ECX: SSE3, SSSE3, FMA, CMPXCHG16B, SSE4.1, SSE4.2, MOVBE, POPCNT,
    // XSAVE, OSXSAVE, AVX, F16C.
    const unsigned leaf1 = (1u << 0) | (1u << 9) | (1u << 12) | (1u << 13) | (1u << 19) | (1u << 20)
                         | (1u << 22) | (1u << 23) | (1u << 26) | (1u << 27) | (1u << 28) | (1u << 29);
    // Leaf 7 EBX: BMI1, AVX2, BMI2. Leaf 0x80000001 ECX: LAHF/SAHF, LZCNT.
    const unsigned leaf7 = (1u << 3) | (1u << 5) | (1u << 8), extended = (1u << 0) | (1u << 5);
    if (!__get_cpuid(1, &a, &b, &c, &d) || (c & leaf1) != leaf1) return 0;
    // OSXSAVE makes XGETBV safe; the OS must save the SSE and AVX registers (XCR0 bits 1-2).
    __asm__ volatile("xgetbv" : "=a"(xcr0), "=d"(xcr0_high) : "c"(0));
    (void) xcr0_high;
    if ((xcr0 & 6) != 6) return 0;
    if (!__get_cpuid_count(7, 0, &a, &b, &c, &d) || (b & leaf7) != leaf7) return 0;
    return __get_cpuid(0x80000001, &a, &b, &c, &d) && (c & extended) == extended;
}

int main(int argc, char **argv) {
    (void) argc;
    char path[PATH_MAX + sizeof(".x86-64-v3")];
    ssize_t n = readlink("/proc/self/exe", path, PATH_MAX);
    if (n < 0 || n == PATH_MAX) {
        fputs("Cannot locate the bundled whisper-cli.\n", stderr);
        return 1;
    }
    strcpy(path + n, x86_64_v3() ? ".x86-64-v3" : ".x86-64");
    execv(path, argv);
    perror("Cannot launch the bundled whisper-cli");
    return 1;
}
