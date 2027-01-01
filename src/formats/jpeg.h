// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

#include <stddef.h>
#include <stdint.h>

struct r9_jpeg {
    void *user;
    int (*cancelled)(void *user);
    // Return bytes available until the next read, zero at EOF or SIZE_MAX on error.
    size_t (*read)(void *user, const uint8_t **bytes);
    // Return width * height * 4 writable bytes, or NULL to reject the image.
    uint8_t *(*allocate)(void *user, uint32_t width, uint32_t height, int grayscale,
                         const uint8_t *exif, size_t exif_len);
    char error[256];
};

int r9_decode_jpeg(struct r9_jpeg *request);
