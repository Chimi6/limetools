/* Test-time driver for quirc (github.com/dlbeer/quirc, ISC license), for
 * bench/compare.py: decodes PGM (P5) files and prints one line per QR code,
 * `file<TAB>hex-of-payload<TAB>milliseconds`, or `file<TAB>-<TAB>ms`.
 * Mirrored codes are retried with quirc_flip, as quirc's own tools do.
 * Never shipped; compare.py builds it against a fresh clone of quirc. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "quirc.h"

static unsigned char *read_pgm(const char *path, int *w, int *h) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    char magic[3] = {0};
    int maxv;
    if (fscanf(f, "%2s %d %d %d", magic, w, h, &maxv) != 4 || strcmp(magic, "P5") || maxv != 255) {
        fclose(f);
        return NULL;
    }
    fgetc(f);
    unsigned char *buf = malloc((size_t)*w * *h);
    if (fread(buf, 1, (size_t)*w * *h, f) != (size_t)*w * *h) {
        free(buf);
        buf = NULL;
    }
    fclose(f);
    return buf;
}

int main(int argc, char **argv) {
    struct quirc *q = quirc_new();
    for (int i = 1; i < argc; i++) {
        int w, h;
        unsigned char *img = read_pgm(argv[i], &w, &h);
        if (!img) continue;
        struct timespec t0, t1;
        clock_gettime(CLOCK_MONOTONIC, &t0);
        quirc_resize(q, w, h);
        int qw, qh;
        unsigned char *dst = quirc_begin(q, &qw, &qh);
        memcpy(dst, img, (size_t)w * h);
        quirc_end(q);
        int n = quirc_count(q), printed = 0;
        static struct quirc_code code;
        static struct quirc_data data[16];
        int ok[16] = {0};
        for (int k = 0; k < n && k < 16; k++) {
            quirc_extract(q, k, &code);
            quirc_decode_error_t err = quirc_decode(&code, &data[k]);
            if (err == QUIRC_ERROR_DATA_ECC) {
                quirc_flip(&code);
                err = quirc_decode(&code, &data[k]);
            }
            ok[k] = !err;
        }
        clock_gettime(CLOCK_MONOTONIC, &t1);
        double ms = (t1.tv_sec - t0.tv_sec) * 1e3 + (t1.tv_nsec - t0.tv_nsec) / 1e6;
        for (int k = 0; k < n && k < 16; k++) {
            if (!ok[k]) continue;
            printf("%s\t", argv[i]);
            for (int j = 0; j < data[k].payload_len; j++) printf("%02x", data[k].payload[j]);
            printf("\t%.3f\n", ms);
            printed = 1;
        }
        if (!printed) printf("%s\t-\t%.3f\n", argv[i], ms);
        free(img);
    }
    quirc_destroy(q);
    return 0;
}
