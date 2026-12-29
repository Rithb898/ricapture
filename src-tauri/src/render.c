// GtkGLArea supplies the current GL context and the destination framebuffer.
// RGB8 ignores the unused alpha byte of BGR0. No JPEG or chroma subsampling.
#include <epoxy/gl.h>
#include <math.h>

typedef struct {
    GLuint texture, framebuffer;
    int width, height;
} Surface;

typedef struct {
    Surface raw, scaled;
} Renderer;

static void prepare(Surface *s, int width, int height) {
    if (!s->texture) {
        glGenTextures(1, &s->texture);
        glGenFramebuffers(1, &s->framebuffer);
    }
    glBindTexture(GL_TEXTURE_2D, s->texture);
    if (width != s->width || height != s->height) {
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGB8, width, height, 0, GL_BGRA, GL_UNSIGNED_BYTE, NULL);
        glBindFramebuffer(GL_READ_FRAMEBUFFER, s->framebuffer);
        glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, s->texture, 0);
        s->width = width;
        s->height = height;
    }
}

static void release(Surface *s) {
    glDeleteFramebuffers(1, &s->framebuffer);
    glDeleteTextures(1, &s->texture);
    *s = (Surface){0};
}

void preview_release(Renderer *r) {
    release(&r->raw);
    release(&r->scaled);
}

int preview_draw(Renderer *r, const unsigned char *data, int w, int h,
                 int target_w, int target_h, int view_w, int view_h) {
    GLint read, draw, texture;
    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &read);
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &draw);
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &texture);
    prepare(&r->raw, w, h);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, w, h, GL_BGRA, GL_UNSIGNED_BYTE, data);

    // One bilinear pass averages exactly four source pixels at half size.
    // Keep the full-resolution path free of an intermediate resample.
    Surface *frame = &r->raw;
    if (target_w != w || target_h != h) {
        prepare(&r->scaled, target_w, target_h);
        glBindFramebuffer(GL_READ_FRAMEBUFFER, r->raw.framebuffer);
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, r->scaled.framebuffer);
        glBlitFramebuffer(0, 0, w, h, 0, 0, target_w, target_h, GL_COLOR_BUFFER_BIT, GL_LINEAR);
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, draw);
        frame = &r->scaled;
    }

    double scale = fmin((double)view_w / w, (double)view_h / h);
    int dw = fmax(1, lround(scale * w)), dh = fmax(1, lround(scale * h));
    int x = (view_w - dw) / 2, y = (view_h - dh) / 2;
    int level = 0, sw = frame->width, sh = frame->height;
    // Prefilter tiny tiles instead of skipping thin strokes at large reductions.
    if (sw >= dw * 2 && sh >= dh * 2) {
        glBindTexture(GL_TEXTURE_2D, frame->texture);
        glGenerateMipmap(GL_TEXTURE_2D);
        while (sw >= dw * 2 && sh >= dh * 2) {
            sw /= 2;
            sh /= 2;
            level++;
        }
    }
    glBindFramebuffer(GL_READ_FRAMEBUFFER, frame->framebuffer);
    if (level)
        glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, frame->texture, level);
    glClearColor(0.035f, 0.043f, 0.051f, 1.f);
    glClear(GL_COLOR_BUFFER_BIT);
    glBlitFramebuffer(0, sh, sw, 0, x, y, x + dw, y + dh, GL_COLOR_BUFFER_BIT, GL_LINEAR);
    if (level)
        glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, frame->texture, 0);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, read);
    glBindTexture(GL_TEXTURE_2D, texture);
    return glGetError() == GL_NO_ERROR;
}
