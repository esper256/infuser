// Negative hosted fixture. Healthy during packaging and at runtime, but
// deliberately never registers or reports the initial session directory.
#include <arpa/inet.h>
#include <signal.h>
#include <unistd.h>
int main(void) {
    signal(SIGPIPE, SIG_IGN);
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(8080),
                               .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) || listen(fd, 8)) return 1;
    for (;;) {
        int client = accept(fd, NULL, NULL);
        if (client < 0) return 2;
        char buf[1024];
        const char ok[] = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        if (read(client, buf, sizeof(buf)) > 0) write(client, ok, sizeof(ok)-1);
        close(client);
    }
}
