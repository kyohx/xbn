/* Keep the measured child's pre-exec memory floor independent of Python. */
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int64_t ns(struct timespec t) {
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
static int64_t cpu_ns(struct timeval t) {
    return (int64_t)t.tv_sec * 1000000000 + t.tv_usec * 1000;
}
int main(int argc, char **argv) {
    struct timespec start, end;
    struct rusage usage;
    if (argc < 2 || clock_gettime(CLOCK_MONOTONIC, &start) < 0) return 125;
    pid_t child = fork();
    if (child == 0) {
        alarm(120);
        execv(argv[1], argv + 1);
        perror(argv[1]);
        _exit(127);
    }
    if (child < 0) { perror("fork"); return 125; }
    int status;
    pid_t got;
    do { got = wait4(child, &status, 0, &usage); } while (got < 0 && errno == EINTR);
    if (got < 0 || clock_gettime(CLOCK_MONOTONIC, &end) < 0) return 125;
    if (!WIFEXITED(status)) return WIFSIGNALED(status) ? 128 + WTERMSIG(status) : 125;
    if (WEXITSTATUS(status)) return WEXITSTATUS(status);
    int64_t rss = usage.ru_maxrss;
#if defined(__linux__)
    rss *= 1024;  /* KiB on Linux; bytes on macOS. */
#elif !defined(__APPLE__)
#error "Check this platform's ru_maxrss units first"
#endif
    fprintf(stderr, "XBN_PROCESS_METRICS %" PRId64 " %" PRId64 " %" PRId64 "\n",
            ns(end) - ns(start), cpu_ns(usage.ru_utime) + cpu_ns(usage.ru_stime), rss);
    return 0;
}
