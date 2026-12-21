// Static, engine-independent fixture for the network-free readiness check.
#include <arpa/inet.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

int main(void) {
    struct stat file;
    if (getuid() != 1000 || getenv("INFUSER_SERVER_TOKEN") || getenv("INFUSER_INSTANCE_TOKEN")
        || getenv("INFUSER_PARENT_SENTINEL") || getenv("HTTP_PROXY") || getenv("http_proxy") || access("/var/run/docker.sock", F_OK) == 0
        || !getenv("PORT") || strcmp(getenv("PORT"), "8080")
        || stat("/app/bin/duel", &file) || (file.st_mode & 0777) != 0555 || file.st_uid
        || stat("/app/catalog", &file) || (file.st_mode & 0777) != 0444 || file.st_uid)
        return 1;
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(8080)};
    if (bind(fd, (struct sockaddr*)&addr, sizeof(addr)) || listen(fd, 8)) return 2;
    for (;;) {
        int client = accept(fd, NULL, NULL);
        if (client < 0) return 3;
        char buf[512] = {0};
        if (read(client, buf, sizeof(buf)) > 0) {
            const char *response = !memcmp(buf, "GET /ready ", 11)
                ? "HTTP/1.1 200 OK\r\n\r\nSECRET_BODY"
                : "HTTP/1.1 204 No Content\r\n\r\n";
            write(1, "SECRET_STDOUT\n", 14);
            write(client, response, strlen(response));
        }
        close(client);
    }
}
