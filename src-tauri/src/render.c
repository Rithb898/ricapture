// GtkGLArea supplies the current GL context and the destination framebuffer.
// RGB8 ignores the unused alpha byte of BGR0. No JPEG or chroma subsampling.
#include <epoxy/egl.h>
#include <epoxy/gl.h>
#include <fcntl.h>
#include <gbm.h>
#include <math.h>
#include <unistd.h>

int preview_allocate(int w, int h, unsigned format, unsigned *stride) {
    if (format != GBM_FORMAT_XRGB8888 && format != GBM_FORMAT_ARGB8888 &&
        format != GBM_FORMAT_XBGR8888 && format != GBM_FORMAT_ABGR8888)
        return -1;
    int node = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
    if (node < 0)
        return -1;
    int fd = -1;
    struct gbm_device *device = gbm_create_device(node);
    if (device) {
        struct gbm_bo *bo =
            gbm_bo_create(device, w, h, format, GBM_BO_USE_LINEAR | GBM_BO_USE_RENDERING);
        if (bo) {
            if (gbm_bo_get_modifier(bo) == 0 && gbm_bo_get_plane_count(bo) == 1) {
                *stride = gbm_bo_get_stride(bo);
                fd = gbm_bo_get_fd(bo);
            }
            gbm_bo_destroy(bo);
        }
        gbm_device_destroy(device);
    }
    close(node);
    return fd;
}

// Import the compositor buffer and copy it into the private RGB texture.
// The GPU completes this copy before the producer can reuse the descriptor.
static int import_frame(int fd, unsigned stride, unsigned format, int w, int h) {
    EGLDisplay display = eglGetCurrentDisplay();
    if (display == EGL_NO_DISPLAY ||
        !epoxy_has_egl_extension(display, "EGL_EXT_image_dma_buf_import") ||
        !epoxy_has_gl_extension("GL_OES_EGL_image"))
        return 0;
    EGLint attributes[] = {EGL_WIDTH,
                           w,
                           EGL_HEIGHT,
                           h,
                           EGL_LINUX_DRM_FOURCC_EXT,
                           (EGLint)format,
                           EGL_DMA_BUF_PLANE0_FD_EXT,
                           fd,
                           EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                           0,
                           EGL_DMA_BUF_PLANE0_PITCH_EXT,
                           (EGLint)stride,
                           EGL_NONE};
    EGLImageKHR image =
        eglCreateImageKHR(display, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT, NULL, attributes);
    if (image == EGL_NO_IMAGE_KHR)
        return 0;
    GLuint ext, fbo;
    GLint dest;
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &dest);
    glGenTextures(1, &ext);
    glBindTexture(GL_TEXTURE_2D, ext);
    glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, image);
    glGenFramebuffers(1, &fbo);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, fbo);
    glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, ext, 0);
    glBindTexture(GL_TEXTURE_2D, dest);
    glCopyTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
    glFinish();
    glDeleteFramebuffers(1, &fbo);
    glDeleteTextures(1, &ext);
    eglDestroyImageKHR(display, image);
    return glGetError() == GL_NO_ERROR;
}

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
        glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, s->texture,
                               0);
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

int preview_draw(Renderer *r, const unsigned char *data, int fd, unsigned stride, unsigned format,
                 int w, int h, int target_w, int target_h, int view_w, int view_h) {
    GLint read, draw, texture;
    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &read);
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &draw);
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &texture);
    prepare(&r->raw, w, h);
    if (fd >= 0) {
        if (!import_frame(fd, stride, format, w, h)) {
            glBindFramebuffer(GL_READ_FRAMEBUFFER, read);
            glBindTexture(GL_TEXTURE_2D, texture);
            return 0;
        }
    } else if (data)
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
        glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                               frame->texture, level);
    glClearColor(0.035f, 0.043f, 0.051f, 1.f);
    glClear(GL_COLOR_BUFFER_BIT);
    glBlitFramebuffer(0, sh, sw, 0, x, y, x + dw, y + dh, GL_COLOR_BUFFER_BIT, GL_LINEAR);
    if (level)
        glFramebufferTexture2D(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                               frame->texture, 0);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, read);
    glBindTexture(GL_TEXTURE_2D, texture);
    return glGetError() == GL_NO_ERROR;
}

void swap_rb(unsigned char *p, size_t len) {
    for (size_t i = 0; i < len; i += 4) {
        unsigned char red = p[i];
        p[i] = p[i + 2];
        p[i + 2] = red;
    }
}
