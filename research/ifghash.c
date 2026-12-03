#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
/* Reads file paths from stdin, prints "hash<TAB>path". */
int main(void) {
    char path[4096]; static unsigned char buf[1 << 16];
    while (fgets(path, sizeof path, stdin)) {
        path[strcspn(path, "\n")] = 0;
        FILE *f = fopen(path, "rb"); if (!f) continue;
        uint32_t h = 0; uint64_t i = 0; size_t n;
        while ((n = fread(buf, 1, sizeof buf, f)) > 0)
            for (size_t k = 0; k < n; k++) {
                uint32_t x = buf[k]; i++;
                h = (h << 6) | (h >> 26); h ^= x; h += ((x + 1) * (uint32_t)i) << 8;
            }
        fclose(f); printf("%08x\t%s\n", h, path);
    }
    return 0;
}
