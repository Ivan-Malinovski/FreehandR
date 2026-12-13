// Linux: time a single CLI process without including the Python benchmark driver in peak RSS.
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 2) return 1;
    struct timespec start, end;
    struct rusage usage;
    int status;
    if (clock_gettime(CLOCK_MONOTONIC, &start)) return 1;
    pid_t pid = fork();
    if (pid < 0) return 1;
    if (pid == 0) {
        execv(argv[1], argv + 1);
        perror("execv");
        _exit(127);
    }
    if (wait4(pid, &status, 0, &usage) < 0 || clock_gettime(CLOCK_MONOTONIC, &end)) return 1;
    if (!WIFEXITED(status) || WEXITSTATUS(status)) return 1;
    fprintf(stderr, "\nMETRICS %.6f %ld\n", (end.tv_sec - start.tv_sec) * 1000.0 +
            (end.tv_nsec - start.tv_nsec) / 1e6, usage.ru_maxrss);
    return 0;
}
