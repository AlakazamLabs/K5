/*
 * LD_PRELOAD for a throwaway mail server in a test: it stays on this machine.
 *
 * - bind: always 127.0.0.1. The mail ports move to CONFINE_BASE + n (n = the
 *   port's place in `ports`); any other port stays as it is (a resolver's
 *   own socket: binding on loopback reaches nothing, and a refusal only
 *   makes the server wait for its lookups).
 * - connect and the send calls: only to loopback, CONFINE_BASE .. +99.
 *   Everything else, DNS too, is refused.
 * - a name lookup answers 127.0.0.1, so settings that name an outside host
 *   still load, and whatever then connects is refused by the rule above.
 *
 * Every refusal is one "CONFINE ..." line on stderr.
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#define REAL(fn)                                   \
    static __typeof__(fn) *real;                   \
    if (!real) real = dlsym(RTLD_NEXT, #fn)

static const int ports[] = {25, 465, 993, 995, 4190, 443, 8080, 8180, 587, 143, 8443};

static int base(void) {
    const char *b = getenv("CONFINE_BASE");
    return b ? atoi(b) : 0;
}

static int moved(int port) {
    for (unsigned i = 0; i < sizeof ports / sizeof *ports; i++) {
        if (ports[i] == port) return base() + (int)i;
    }
    return port;
}

static void note(const char *what, const char *host, int port) {
    char line[400];
    int n = snprintf(line, sizeof line, "CONFINE %s %.255s %d\n", what, host, port);
    if (write(2, line, n) < 0) { /* nothing to do about it */ }
}

/* 1 = not an IP address (a unix socket); else fills host, port, loopback. */
static int parse(const struct sockaddr *a, char *host, int *port, int *loopback) {
    if (a->sa_family == AF_INET) {
        const struct sockaddr_in *s = (const void *)a;
        inet_ntop(AF_INET, &s->sin_addr, host, 64);
        *port = ntohs(s->sin_port);
        *loopback = (ntohl(s->sin_addr.s_addr) >> 24) == 127;
        return 0;
    }
    if (a->sa_family == AF_INET6) {
        const struct sockaddr_in6 *s = (const void *)a;
        inet_ntop(AF_INET6, &s->sin6_addr, host, 64);
        *port = ntohs(s->sin6_port);
        *loopback = IN6_IS_ADDR_LOOPBACK(&s->sin6_addr) || (IN6_IS_ADDR_V4MAPPED(&s->sin6_addr) && s->sin6_addr.s6_addr[12] == 127);
        return 0;
    }
    return 1;
}

static int may_send(const char *what, const struct sockaddr *a) {
    char host[64] = "?";
    int port = 0, loopback = 0;
    if (!a || parse(a, host, &port, &loopback)) return 1;
    if (loopback && port >= base() && port < base() + 100) return 1;
    note(what, host, port);
    errno = ENETUNREACH;
    return 0;
}

int bind(int fd, const struct sockaddr *a, socklen_t len) {
    REAL(bind);
    char host[64];
    int port, loopback;
    if (parse(a, host, &port, &loopback)) return real(fd, a, len);
    int to = moved(port);
    if (a->sa_family == AF_INET) {
        struct sockaddr_in s = *(const struct sockaddr_in *)a;
        s.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        s.sin_port = htons(to);
        return real(fd, (void *)&s, sizeof s);
    }
    struct sockaddr_in6 s = *(const struct sockaddr_in6 *)a;
    int off = 0;
    setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &off, sizeof off);
    inet_pton(AF_INET6, "::ffff:127.0.0.1", &s.sin6_addr);
    s.sin6_port = htons(to);
    return real(fd, (void *)&s, sizeof s);
}

int connect(int fd, const struct sockaddr *a, socklen_t len) {
    REAL(connect);
    return may_send("connect-refused", a) ? real(fd, a, len) : -1;
}

ssize_t sendto(int fd, const void *b, size_t n, int flags, const struct sockaddr *a, socklen_t len) {
    REAL(sendto);
    return may_send("send-refused", a) ? real(fd, b, n, flags, a, len) : -1;
}

ssize_t sendmsg(int fd, const struct msghdr *m, int flags) {
    REAL(sendmsg);
    return may_send("send-refused", m->msg_name) ? real(fd, m, flags) : -1;
}

int sendmmsg(int fd, struct mmsghdr *m, unsigned int n, int flags) {
    REAL(sendmmsg);
    for (unsigned i = 0; i < n; i++) {
        if (!may_send("send-refused", m[i].msg_hdr.msg_name)) return -1;
    }
    return real(fd, m, n, flags);
}

int getaddrinfo(const char *host, const char *service, const struct addrinfo *hints, struct addrinfo **out) {
    REAL(getaddrinfo);
    if (host && strcmp(host, "localhost") && strncmp(host, "127.", 4) && strcmp(host, "::1")) {
        note("lookup-answered-127.0.0.1", host, 0);
        host = "127.0.0.1";
    }
    return real(host, service, hints, out);
}
