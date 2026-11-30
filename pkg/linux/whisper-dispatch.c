// Linux x86-64: both implementations are private, statically linked to whisper/ggml.
// execv preserves the PID for cancellation; never search the launch directory or PATH.
#include <limits.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    (void) argc;
    char path[PATH_MAX + sizeof(".x86-64-v3")];
    ssize_t n = readlink("/proc/self/exe", path, PATH_MAX);
    if (n < 0 || n == PATH_MAX) {
        fputs("Cannot locate the bundled whisper-cli.\n", stderr);
        return 1;
    }
    strcpy(path + n, __builtin_cpu_supports("x86-64-v3") ? ".x86-64-v3" : ".x86-64");
    execv(path, argv);
    perror("Cannot launch the bundled whisper-cli");
    return 1;
}
