// Linux x86_64 helper. Runs either as the confined relay or the initial
// sandbox process. Neither mode receives a host credential or grant proof.
#define _GNU_SOURCE
#include <fcntl.h>
#include <linux/landlock.h>
#include <netinet/in.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <unistd.h>

static int channel(const char *path) {
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    if (strlen(path) >= sizeof(addr.sun_path)) _exit(86);
    strcpy(addr.sun_path, path);
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (connect(fd, (void *)&addr, sizeof(addr))) _exit(86);
    return fd;
}

static void relay(int a, int b, int output) {
    struct pollfd pipes[2] = {{a, POLLIN, 0}, {b, POLLIN, 0}};
    char buffer[16384];
    while (poll(pipes, 2, -1) > 0) {
        for (int i = 0; i < 2; ++i) {
            if (!pipes[i].revents) continue;
            ssize_t len = read(pipes[i].fd, buffer, sizeof(buffer));
            if (len <= 0) _exit(0);
            for (ssize_t off = 0; off < len;) {
                ssize_t n = write(i ? output : b, buffer + off, len - off);
                if (n <= 0) _exit(0);
                off += n;
            }
        }
    }
    _exit(1);
}

// A loopback CONNECT proxy inside the private network namespace. The outer
// supervisor restricts CONNECT to the provider's HTTPS endpoints.
static void forward(void) {
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(39964),
                               .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    if (bind(fd, (void *)&addr, sizeof(addr)) || listen(fd, 16)) _exit(89);
    int kid = fork();
    if (kid < 0) _exit(90);
    if (kid) { close(fd); return; }
    close(0); close(1); close(2);
    signal(SIGCHLD, SIG_IGN);
    for (;;) {
        int client = accept(fd, NULL, NULL);
        if (client < 0) _exit(1);
        if (fork() == 0) {
            close(fd);
            relay(client, channel("/transport"), client);
        }
        close(client);
    }
}

#define READ (LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR)
#define EXEC LANDLOCK_ACCESS_FS_EXECUTE
// Landlock filesystem rights through TRUNCATE, including REFER.
#define ALL ((1ULL << 15) - 1)
static void allow(int rules, const char *name, uint64_t rights) {
    int fd = open(name, O_PATH | O_CLOEXEC);
    struct landlock_path_beneath_attr entry = {.allowed_access = rights, .parent_fd = fd};
    if (fd < 0 || syscall(SYS_landlock_add_rule, rules, LANDLOCK_RULE_PATH_BENEATH, &entry, 0))
        _exit(95);
    close(fd);
}

int main(int argc, char **argv) {
    if (argc == 1) relay(0, channel("/bridge"), 1);
    if (argc < 3) return 90;
    struct landlock_ruleset_attr attr = {.handled_access_fs = ALL};
    int rules = syscall(SYS_landlock_create_ruleset, &attr, sizeof(attr), 0);
    if (rules < 0) return 91;
    allow(rules, "/usr/lib", READ | EXEC);
    allow(rules, "/usr/lib64", READ | EXEC);
    allow(rules, "/bin", READ);
    allow(rules, argv[2], EXEC);
    if (!strcmp(argv[2], "/bin/codex"))
        allow(rules, "/bin/codex-code-mode-host", EXEC);
    allow(rules, "/bin/tyller-bridge", EXEC);
    allow(rules, "/private", LANDLOCK_ACCESS_FS_READ_FILE);
    allow(rules, "/tmp", ALL & ~EXEC);
    allow(rules, "/home/test", ALL & ~EXEC);
    allow(rules, "/dev", READ | LANDLOCK_ACCESS_FS_WRITE_FILE | (1ULL << 14));
    // Both Bun processes need self/maps. Only OpenCode gets a new PID-local procfs.
    if (!strcmp(argv[2], "/bin/opencode"))
        allow(rules, "/proc", LANDLOCK_ACCESS_FS_READ_FILE);
    allow(rules, "/etc", READ);
    allow(rules, argv[1], READ);
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || syscall(SYS_landlock_restrict_self, rules, 0))
        return 92;
    close(rules);
    forward();
    execv(argv[2], argv + 2);
    return 93;
}
