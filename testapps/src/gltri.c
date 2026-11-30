/* gltri.exe: animated triangle through opengl32.dll + WGL.
 *   --gl core     (default) wglCreateContextAttribsARB core profile, VAO/VBO
 *                 + GLSL 150 shaders. Version from --glver (default 3.3).
 *   --gl compat   plain wglCreateContext (legacy/compat context), glBegin/glEnd.
 *   --glver X.Y   context version to request in core mode, e.g. 4.1 or 4.6
 *                 (Apple's GL tops out at 4.1; higher needs e.g. WineMetalGL).
 * No silent fallback: if the requested context cannot be created, FAIL.
 */
#include "common.h"
#include <GL/gl.h>
#include <GL/glext.h>
#include <GL/wglext.h>
#include <math.h>
#include <string.h>

static int g_core = 1, g_major = 3, g_minor = 3;

#define GLFUNCS(X) \
    X(PFNGLGENBUFFERSPROC, glGenBuffers) \
    X(PFNGLBINDBUFFERPROC, glBindBuffer) \
    X(PFNGLBUFFERDATAPROC, glBufferData) \
    X(PFNGLGENVERTEXARRAYSPROC, glGenVertexArrays) \
    X(PFNGLBINDVERTEXARRAYPROC, glBindVertexArray) \
    X(PFNGLVERTEXATTRIBPOINTERPROC, glVertexAttribPointer) \
    X(PFNGLENABLEVERTEXATTRIBARRAYPROC, glEnableVertexAttribArray) \
    X(PFNGLCREATESHADERPROC, glCreateShader) \
    X(PFNGLSHADERSOURCEPROC, glShaderSource) \
    X(PFNGLCOMPILESHADERPROC, glCompileShader) \
    X(PFNGLGETSHADERIVPROC, glGetShaderiv) \
    X(PFNGLGETSHADERINFOLOGPROC, glGetShaderInfoLog) \
    X(PFNGLCREATEPROGRAMPROC, glCreateProgram) \
    X(PFNGLATTACHSHADERPROC, glAttachShader) \
    X(PFNGLBINDATTRIBLOCATIONPROC, glBindAttribLocation) \
    X(PFNGLBINDFRAGDATALOCATIONPROC, glBindFragDataLocation) \
    X(PFNGLLINKPROGRAMPROC, glLinkProgram) \
    X(PFNGLGETPROGRAMIVPROC, glGetProgramiv) \
    X(PFNGLGETPROGRAMINFOLOGPROC, glGetProgramInfoLog) \
    X(PFNGLUSEPROGRAMPROC, glUseProgram) \
    X(PFNGLGETUNIFORMLOCATIONPROC, glGetUniformLocation) \
    X(PFNGLUNIFORM4FPROC, glUniform4f)

#define DECLARE(t, n) static t p_##n;
GLFUNCS(DECLARE)

static PFNWGLCREATECONTEXTATTRIBSARBPROC p_wglCreateContextAttribsARB;
static PFNWGLSWAPINTERVALEXTPROC p_wglSwapIntervalEXT;
static PFNWGLGETSWAPINTERVALEXTPROC p_wglGetSwapIntervalEXT;
static PFNWGLGETEXTENSIONSSTRINGARBPROC p_wglGetExtensionsStringARB;

static const char *vs_src =
    "#version 150\n"
    "in vec2 a_pos;\n"
    "in vec3 a_col;\n"
    "uniform vec4 u_rot;\n"
    "out vec3 v_col;\n"
    "void main() {\n"
    "  vec2 p = vec2(a_pos.x * u_rot.x - a_pos.y * u_rot.y, a_pos.x * u_rot.y + a_pos.y * u_rot.x);\n"
    "  p.x *= u_rot.z;\n"
    "  gl_Position = vec4(p, 0.0, 1.0);\n"
    "  v_col = a_col;\n"
    "}\n";
static const char *fs_src =
    "#version 150\n"
    "in vec3 v_col;\n"
    "out vec4 o_col;\n"
    "void main() { o_col = vec4(v_col, 1.0); }\n";

static int extra_args(int argc, char **argv, int *i)
{
    const char *v;
    if ((v = tri_arg_value(argc, argv, i, "--gl"))) {
        if (!strcmp(v, "core")) g_core = 1;
        else if (!strcmp(v, "compat")) g_core = 0;
        else return 0;
        return 1;
    }
    if ((v = tri_arg_value(argc, argv, i, "--glver")))
        return sscanf(v, "%d.%d", &g_major, &g_minor) == 2 && g_major >= 1;
    return 0;
}

static void *get_proc(const char *name)
{
    void *p = (void *)wglGetProcAddress(name);
    if (p == (void *)0 || p == (void *)1 || p == (void *)2 || p == (void *)3 || p == (void *)-1) return NULL;
    return p;
}

static GLuint compile_shader(GLenum type, const char *src)
{
    GLuint s = p_glCreateShader(type);
    GLint ok = 0;
    p_glShaderSource(s, 1, &src, NULL);
    p_glCompileShader(s);
    p_glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char log[1024] = "";
        p_glGetShaderInfoLog(s, sizeof log, NULL, log);
        tri_fail("%s shader compile failed: %s", type == GL_VERTEX_SHADER ? "vertex" : "fragment", log);
    }
    return s;
}

int main(int argc, char **argv)
{
    tri_opts o;
    HWND hwnd;
    HDC dc;
    HGLRC legacy, rc;
    PIXELFORMATDESCRIPTOR pfd;
    int pf, frame, w, h;
    GLuint prog = 0, vao = 0, vbo = 0;
    GLint loc_rot = -1, ok = 0;
    GLenum err;
    char adapter[512];
    const char *s;

    tri_init(&o, "opengl", argc, argv, extra_args, "[--gl core|compat] [--glver X.Y]");
    o.fs_change_display_mode = 1;
    hwnd = tri_create_window(&o, "wintomac gltri");
    dc = GetDC(hwnd);

    memset(&pfd, 0, sizeof pfd);
    pfd.nSize = sizeof pfd;
    pfd.nVersion = 1;
    pfd.dwFlags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER;
    pfd.iPixelType = PFD_TYPE_RGBA;
    pfd.cColorBits = 32;
    pfd.cAlphaBits = 8;
    pfd.cDepthBits = 24;
    pfd.cStencilBits = 8;
    pfd.iLayerType = PFD_MAIN_PLANE;
    pf = ChoosePixelFormat(dc, &pfd);
    if (!pf) tri_fail("ChoosePixelFormat failed (%lu)", GetLastError());
    if (!SetPixelFormat(dc, pf, &pfd)) tri_fail("SetPixelFormat failed (%lu)", GetLastError());
    DescribePixelFormat(dc, pf, sizeof pfd, &pfd);
    tri_kv("pixel_format", "%d color=%d depth=%d stencil=%d", pf, pfd.cColorBits, pfd.cDepthBits, pfd.cStencilBits);

    legacy = wglCreateContext(dc);
    if (!legacy) tri_fail("wglCreateContext failed (%lu)", GetLastError());
    if (!wglMakeCurrent(dc, legacy)) tri_fail("wglMakeCurrent(legacy) failed (%lu)", GetLastError());
    p_wglCreateContextAttribsARB = (PFNWGLCREATECONTEXTATTRIBSARBPROC)get_proc("wglCreateContextAttribsARB");
    p_wglSwapIntervalEXT = (PFNWGLSWAPINTERVALEXTPROC)get_proc("wglSwapIntervalEXT");
    p_wglGetSwapIntervalEXT = (PFNWGLGETSWAPINTERVALEXTPROC)get_proc("wglGetSwapIntervalEXT");
    p_wglGetExtensionsStringARB = (PFNWGLGETEXTENSIONSSTRINGARBPROC)get_proc("wglGetExtensionsStringARB");

    rc = legacy;
    if (g_core) {
        int attribs[] = {
            WGL_CONTEXT_MAJOR_VERSION_ARB, g_major,
            WGL_CONTEXT_MINOR_VERSION_ARB, g_minor,
            WGL_CONTEXT_PROFILE_MASK_ARB, WGL_CONTEXT_CORE_PROFILE_BIT_ARB,
            0,
        };
        tri_kv("gl_requested", "%d.%d core", g_major, g_minor);
        if (!p_wglCreateContextAttribsARB) tri_fail("wglCreateContextAttribsARB unavailable (no WGL_ARB_create_context)");
        rc = p_wglCreateContextAttribsARB(dc, NULL, attribs);
        if (!rc) tri_fail("wglCreateContextAttribsARB(%d.%d core) failed (err 0x%lx)", g_major, g_minor, GetLastError());
        wglMakeCurrent(NULL, NULL);
        wglDeleteContext(legacy);
        if (!wglMakeCurrent(dc, rc)) tri_fail("wglMakeCurrent(core) failed (%lu)", GetLastError());
    } else {
        tri_kv("gl_requested", "legacy (wglCreateContext)");
    }

    s = (const char *)glGetString(GL_RENDERER);
    snprintf(adapter, sizeof adapter, "%s", s ? s : "unknown");
    s = (const char *)glGetString(GL_VENDOR);
    tri_kv("gl_vendor", "%s", s ? s : "?");
    s = (const char *)glGetString(GL_VERSION);
    tri_kv("gl_version", "%s", s ? s : "?");
    s = (const char *)glGetString(0x8B8C /* GL_SHADING_LANGUAGE_VERSION */);
    tri_kv("glsl_version", "%s", s ? s : "none");
    tri_kv("gl_profile", "%s", g_core ? "core" : "compat");
    if (p_wglGetExtensionsStringARB) {
        s = p_wglGetExtensionsStringARB(dc);
        tri_kv("wgl_swap_control", "%d", s && strstr(s, "WGL_EXT_swap_control") ? 1 : 0);
    }

    if (p_wglSwapIntervalEXT) {
        if (!p_wglSwapIntervalEXT(o.vsync ? 1 : 0)) tri_kv("note", "wglSwapIntervalEXT(%d) failed", o.vsync);
        if (p_wglGetSwapIntervalEXT) tri_kv("swap_interval", "%d", p_wglGetSwapIntervalEXT());
    } else {
        tri_kv("note", "wglSwapIntervalEXT unavailable; vsync setting not applied");
    }

    if (g_core) {
        GLuint vs, fs;
#define LOAD(t, n) if (!(p_##n = (t)get_proc(#n))) tri_fail("missing GL entry point " #n);
        GLFUNCS(LOAD)
#undef LOAD
        vs = compile_shader(GL_VERTEX_SHADER, vs_src);
        fs = compile_shader(GL_FRAGMENT_SHADER, fs_src);
        prog = p_glCreateProgram();
        p_glAttachShader(prog, vs);
        p_glAttachShader(prog, fs);
        p_glBindAttribLocation(prog, 0, "a_pos");
        p_glBindAttribLocation(prog, 1, "a_col");
        p_glBindFragDataLocation(prog, 0, "o_col");
        p_glLinkProgram(prog);
        p_glGetProgramiv(prog, GL_LINK_STATUS, &ok);
        if (!ok) {
            char log[1024] = "";
            p_glGetProgramInfoLog(prog, sizeof log, NULL, log);
            tri_fail("program link failed: %s", log);
        }
        loc_rot = p_glGetUniformLocation(prog, "u_rot");
        p_glGenVertexArrays(1, &vao);
        p_glBindVertexArray(vao);
        p_glGenBuffers(1, &vbo);
        p_glBindBuffer(GL_ARRAY_BUFFER, vbo);
        p_glBufferData(GL_ARRAY_BUFFER, sizeof tri_vertices, tri_vertices, GL_STATIC_DRAW);
        p_glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, sizeof(tri_vertex), (const void *)0);
        p_glVertexAttribPointer(1, 3, GL_FLOAT, GL_FALSE, sizeof(tri_vertex), (const void *)(sizeof(float) * 2));
        p_glEnableVertexAttribArray(0);
        p_glEnableVertexAttribArray(1);
        p_glUseProgram(prog);
    }
    if ((err = glGetError()) != GL_NO_ERROR) tri_fail("GL setup error 0x%04x", err);

    tri_client_size(hwnd, &w, &h);
    tri_loop_begin(&o);
    for (frame = 0; frame < o.frames && tri_pump(); frame++) {
        float rot[4], clear_b;
        const char *rb_tag;
        double t = tri_anim_time();
        if (tri_take_resized()) tri_client_size(hwnd, &w, &h);
        tri_rotation(rot, w, h);
        glViewport(0, 0, w, h);
        clear_b = (float)(0.16 + 0.1 * sin(t));
        glClearColor(0.08f, 0.08f, clear_b, 1.0f);
        glClear(GL_COLOR_BUFFER_BIT);
        if (g_core) {
            p_glUniform4f(loc_rot, rot[0], rot[1], rot[2], rot[3]);
            glDrawArrays(GL_TRIANGLES, 0, 3);
        } else {
            int i;
            glBegin(GL_TRIANGLES);
            for (i = 0; i < 3; i++) {
                const tri_vertex *v = &tri_vertices[i];
                glColor3f(v->r, v->g, v->b);
                glVertex2f((v->x * rot[0] - v->y * rot[1]) * rot[2], v->x * rot[1] + v->y * rot[0]);
            }
            glEnd();
        }
        if (frame == 0 && (err = glGetError()) != GL_NO_ERROR) tri_fail("GL draw error 0x%04x", err);
        if ((rb_tag = tri_readback_tag(&o, frame))) {
            /* Back-buffer readback before SwapBuffers (common.h); GL's origin is
             * bottom-left, so (2,2) is still a corner. */
            unsigned char px[2][4];
            glReadBuffer(GL_BACK);
            glPixelStorei(GL_PACK_ALIGNMENT, 1);
            glReadPixels(w / 2, h / 2, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px[0]);
            glReadPixels(2, 2, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px[1]);
            if ((err = glGetError()) != GL_NO_ERROR) tri_fail("readback %s: glReadPixels error 0x%04x", rb_tag, err);
            tri_readback_check(rb_tag, ((unsigned)px[0][0] << 16) | ((unsigned)px[0][1] << 8) | px[0][2],
                               ((unsigned)px[1][0] << 16) | ((unsigned)px[1][1] << 8) | px[1][2],
                               tri_rgb8(0.08f, 0.08f, clear_b));
        }
        if (!SwapBuffers(dc)) tri_fail("SwapBuffers failed (%lu)", GetLastError());
        tri_frame_done();
    }

    tri_report(&o, adapter, w, h);

    wglMakeCurrent(NULL, NULL);
    wglDeleteContext(rc);
    ReleaseDC(hwnd, dc);
    DestroyWindow(hwnd);
    tri_restore_display_mode();
    return 0;
}
