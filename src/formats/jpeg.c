// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

#include "jpeg.h"
#include <setjmp.h>
#include <stdio.h>
#include <string.h>
#include <jpeglib.h>
#include <jerror.h>

#if !defined(LIBJPEG_TURBO_VERSION) || !defined(JCS_ALPHA_EXTENSIONS) || BITS_IN_JSAMPLE != 8
#error "r9view requires libjpeg-turbo with 8-bit RGBA output"
#endif

struct errors {
    struct jpeg_error_mgr base;
    jmp_buf jump;
};

struct source {
    struct jpeg_source_mgr base;
    struct jpeg_progress_mgr monitor;
    struct r9_jpeg *request;
    int eof;
    JOCTET *app1;
    size_t exif_len;
};

static void fail(j_common_ptr c)
{
    longjmp(((struct errors *)c->err)->jump, 1);
}

// libjpeg reports both progressive input passes and output scanlines.
// Jump only after returning from Rust, through the normal cleanup path.
static void progress(j_common_ptr common)
{
    j_decompress_ptr c = (j_decompress_ptr)common;
    struct r9_jpeg *request = ((struct source *)c->src)->request;
    if (request->cancelled(request->user))
        ERREXIT(c, JERR_FILE_READ);
}

static void quiet(j_common_ptr c) { (void)c; }
static void noop(j_decompress_ptr c) { (void)c; }

static boolean fill(j_decompress_ptr c)
{
    static const JOCTET eoi[] = { 0xff, JPEG_EOI };
    struct source *s = (struct source *)c->src;
    if (s->eof)
        ERREXIT(c, JERR_INPUT_EOF);
    size_t n = s->request->read(s->request->user, &s->base.next_input_byte);
    if (n == SIZE_MAX)
        ERREXIT(c, JERR_FILE_READ);
    if (!n) {
        // Like jpeg_stdio_src, tolerate a missing end marker after the header.
        if (!c->input_scan_number)
            ERREXIT(c, JERR_INPUT_EOF);
        s->eof = 1;
        s->base.next_input_byte = eoi;
        n = sizeof(eoi);
    }
    s->base.bytes_in_buffer = n;
    return TRUE;
}

static void skip(j_decompress_ptr c, long count)
{
    struct jpeg_source_mgr *s = c->src;
    if (count <= 0)
        return;
    while ((size_t)count > s->bytes_in_buffer) {
        count -= (long)s->bytes_in_buffer;
        fill(c);
    }
    s->next_input_byte += count;
    s->bytes_in_buffer -= count;
}

// Avoid retaining every APP1 marker (including unrelated XMP documents).
static unsigned next_byte(j_decompress_ptr c)
{
    if (!c->src->bytes_in_buffer)
        fill(c);
    c->src->bytes_in_buffer--;
    return *c->src->next_input_byte++;
}

static boolean app1(j_decompress_ptr c)
{
    struct source *s = (struct source *)c->src;
    unsigned length = next_byte(c) << 8;
    length |= next_byte(c);
    if (length < 2)
        ERREXIT(c, JERR_BAD_LENGTH);
    length -= 2;
    if (s->exif_len || length < 6) {
        skip(c, length);
        return TRUE;
    }
    JOCTET signature[6];
    for (unsigned i = 0; i < sizeof(signature); i++)
        signature[i] = next_byte(c);
    if (memcmp(signature, "Exif\0\0", sizeof(signature))) {
        skip(c, length - sizeof(signature));
        return TRUE;
    }
    s->app1 = (*c->mem->alloc_large)((j_common_ptr)c, JPOOL_IMAGE, length);
    memcpy(s->app1, signature, sizeof(signature));
    for (unsigned i = sizeof(signature); i < length; i++)
        s->app1[i] = next_byte(c);
    s->exif_len = length;
    return TRUE;
}

static void convert_cmyk(JSAMPROW p, JDIMENSION width, int inverted)
{
    for (JDIMENSION x = 0; x < width; x++, p += 4) {
        unsigned k = inverted ? p[3] : 255 - p[3];
        for (int i = 0; i < 3; i++) {
            unsigned color = inverted ? p[i] : 255 - p[i];
            p[i] = (color * k + 127) / 255;
        }
        p[3] = 255;
    }
}

// The mutable decoder and error state live in the caller. No libjpeg call
// happens inside a Rust callback, so longjmp never crosses a Rust frame.
static int decode(j_decompress_ptr c, struct errors *err, struct source *source)
{
    struct r9_jpeg *request = source->request;
    if (setjmp(err->jump)) {
        _Static_assert(JMSG_LENGTH_MAX <= sizeof(request->error), "JPEG error buffer too short");
        (*c->err->format_message)((j_common_ptr)c, request->error);
        return 0;
    }
    jpeg_create_decompress(c);
    c->src = &source->base;
    source->monitor.progress_monitor = progress;
    c->progress = &source->monitor;
    jpeg_set_marker_processor(c, JPEG_APP0 + 1, app1);
    jpeg_read_header(c, TRUE);
    if (c->data_precision != 8)
        ERREXIT1(c, JERR_BAD_PRECISION, c->data_precision);

    int cmyk = c->jpeg_color_space == JCS_CMYK || c->jpeg_color_space == JCS_YCCK;
    JSAMPROW pixels = request->allocate(request->user, c->image_width, c->image_height,
                                        c->jpeg_color_space == JCS_GRAYSCALE, source->app1, source->exif_len);
    if (!pixels)
        return 0;
    c->out_color_space = cmyk ? JCS_CMYK : JCS_EXT_RGBA;
    if (!jpeg_start_decompress(c) || c->output_width != c->image_width ||
        c->output_height != c->image_height || c->output_components != 4)
        ERREXIT(c, JERR_CONVERSION_NOTIMPL);
    while (c->output_scanline < c->output_height) {
        JSAMPROW row = pixels + (size_t)c->output_scanline * c->output_width * 4;
        if (jpeg_read_scanlines(c, &row, 1) != 1)
            ERREXIT(c, JERR_INPUT_EOF);
        if (cmyk)
            convert_cmyk(row, c->output_width, c->saw_Adobe_marker || c->jpeg_color_space == JCS_YCCK);
    }
    return jpeg_finish_decompress(c);
}

int r9_decode_jpeg(struct r9_jpeg *request)
{
    struct jpeg_decompress_struct c = {0};
    struct errors err;
    c.err = jpeg_std_error(&err.base);
    err.base.error_exit = fail;
    err.base.output_message = quiet;
    struct source source = {
        .base = { NULL, 0, noop, fill, skip, jpeg_resync_to_restart, noop },
        .request = request
    };
    int result = decode(&c, &err, &source);
    jpeg_destroy_decompress(&c);
    return result;
}
