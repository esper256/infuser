// Negative hosted fixture. Healthy during packaging and at runtime, but
// deliberately never registers or reports the initial session directory.
#include <arpa/inet.h>
#include <signal.h>
#include <unistd.h>
#include <string.h>
int main(void) {
    signal(SIGPIPE, SIG_IGN);
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(8080),
                               .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) || listen(fd, 8)) return 1;
    for (;;) {
        int client = accept(fd, NULL, NULL);
        if (client < 0) return 2;
        // The guard can send the request in multiple writes. Closing
        // with unread bytes can reset TCP before it receives our 200.
        char buf[1024] = {0};
        size_t used = 0;
        while (used < sizeof(buf)-1 && !strstr(buf, "\r\n\r\n")) {
            ssize_t n = read(client, buf+used, sizeof(buf)-1-used);
            if (n <= 0) break;
            used += n;
        }
        const char ok[] = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        if (strstr(buf, "\r\n\r\n")) write(client, ok, sizeof(ok)-1);
        close(client);
    }
}
