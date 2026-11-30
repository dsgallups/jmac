#include "common.h"
#include "sysinfo.h"
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

const tri_vertex tri_vertices[3] = {
    {  0.00f,  0.60f, 1.0f, 0.0f, 0.0f },
    {  0.52f, -0.30f, 0.0f, 1.0f, 0.0f },
    { -0.52f, -0.30f, 0.0f, 0.0f, 1.0f },
};

static const char *g_api = "?";
static const char *g_prog = "?";
static volatile LONG g_quit;
static volatile LONG g_resized;
static volatile LONG g_mode_changed;
static void (*g_fail_cleanup)(void);
static HANDLE g_watchdog_done;
static int g_timeout_s;

/* Timing is kept in integer QPC ticks relative to g_base: Direct3D 9 drops
 * the x87 FPU to 24-bit precision in 32-bit processes (no FPU_PRESERVE), and
 * absolute tick counts converted to double would then quantize to ~16 ms. */
static LARGE_INTEGER g_freq;
static LONGLONG g_base, g_t0, g_last;
static double g_first_ms;
static double *g_dts;
static int g_ndt, g_cap, g_frames;
static int g_readbacks, g_readback_fail;

static LONGLONG ticks(void)
{
    LARGE_INTEGER c;
    QueryPerformanceCounter(&c);
    return c.QuadPart - g_base;
}

static double ticks_to_ms(LONGLONG t) { return (double)t * 1000.0 / (double)g_freq.QuadPart; }

double tri_now_s(void) { return ticks_to_ms(ticks()) / 1000.0; }

void tri_kv(const char *key, const char *fmt, ...)
{
    va_list ap;
    printf("%s=", key);
    va_start(ap, fmt);
    vprintf(fmt, ap);
    va_end(ap);
    putchar('\n');
    fflush(stdout);
}

void tri_restore_display_mode(void)
{
    if (InterlockedExchange(&g_mode_changed, 0))
        ChangeDisplaySettingsA(NULL, 0);
}

void tri_mode_guard(int on) { InterlockedExchange(&g_mode_changed, on ? 1 : 0); }

int tri_parse_mode(const char *s, int *w, int *h, int *hz)
{
    char *e;
    long a, b, c = 0;
    if (!s || !*s) return 0;
    a = strtol(s, &e, 10);
    if (e == s || (*e != 'x' && *e != 'X')) return 0;
    s = e + 1;
    b = strtol(s, &e, 10);
    if (e == s) return 0;
    if (*e == '@') {
        s = e + 1;
        c = strtol(s, &e, 10);
        if (e == s || c <= 0 || c > 1000) return 0;
    }
    if (*e || a < 320 || b < 200 || a > 16384 || b > 16384) return 0;
    *w = (int)a;
    *h = (int)b;
    *hz = (int)c;
    return 1;
}

void tri_gdi_mode(int *w, int *h, int *hz)
{
    DEVMODEA dm;
    memset(&dm, 0, sizeof dm);
    dm.dmSize = sizeof dm;
    *w = *h = *hz = 0;
    if (EnumDisplaySettingsA(NULL, ENUM_CURRENT_SETTINGS, &dm)) {
        *w = (int)dm.dmPelsWidth;
        *h = (int)dm.dmPelsHeight;
        *hz = (int)dm.dmDisplayFrequency;
    }
}

static void print_desktop(const char *key)
{
    POINT origin = { 0, 0 };
    MONITORINFO mi;
    memset(&mi, 0, sizeof mi);
    mi.cbSize = sizeof mi;
    GetMonitorInfoA(MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY), &mi);
    tri_kv(key, "%ldx%ld", mi.rcMonitor.right - mi.rcMonitor.left, mi.rcMonitor.bottom - mi.rcMonitor.top);
}

void tri_print_display(const char *mode_key, const char *desktop_key)
{
    int w, h, hz;
    tri_gdi_mode(&w, &h, &hz);
    tri_kv(mode_key, "%dx%d@%d", w, h, hz);
    if (desktop_key) print_desktop(desktop_key);
}

void tri_check_mode_restored(int w0, int h0)
{
    int w = 0, h = 0, hz = 0, i;
    for (i = 0; i < 30; i++) {
        tri_pump();
        tri_gdi_mode(&w, &h, &hz);
        if (w == w0 && h == h0) break;
        Sleep(100);
    }
    tri_kv("display_mode_restored", "%dx%d@%d", w, h, hz);
    print_desktop("desktop_restored");
    tri_kv("display_mode_restore", "%s", w == w0 && h == h0 ? "ok" : "MISMATCH");
}

void tri_on_fail(void (*fn)(void)) { g_fail_cleanup = fn; }

void tri_fail(const char *fmt, ...)
{
    static volatile LONG once;
    char buf[2048], *p;
    va_list ap;

    if (InterlockedExchange(&once, 1)) ExitProcess(1);
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    for (p = buf; *p; p++)
        if (*p == '\r' || *p == '\n') *p = ' ';
    printf("FAIL %s %s\n", g_api, buf);
    fflush(stdout);
    if (g_fail_cleanup) {
        void (*f)(void) = g_fail_cleanup;
        g_fail_cleanup = NULL;
        f();
    }
    tri_restore_display_mode();
    ExitProcess(1);
}

const char *tri_utf8(const WCHAR *w)
{
    static char buf[4][512];
    static int idx;
    char *b = buf[idx++ & 3];
    if (!WideCharToMultiByte(CP_UTF8, 0, w, -1, b, sizeof buf[0], NULL, NULL))
        strcpy(b, "?");
    return b;
}

int tri_parse_int(const char *s, int *out)
{
    char *e;
    long v;
    if (!s || !*s) return 0;
    v = strtol(s, &e, 10);
    if (*e) return 0;
    *out = (int)v;
    return 1;
}

const char *tri_arg_value(int argc, char **argv, int *i, const char *name)
{
    size_t n = strlen(name);
    const char *a = argv[*i];
    if (strncmp(a, name, n) != 0) return NULL;
    if (a[n] == '=') return a + n + 1;
    if (a[n] != 0) return NULL;
    if (*i + 1 >= argc) {
        fprintf(stderr, "%s: missing value for %s\n", g_prog, name);
        printf("FAIL %s bad-args missing value for %s\n", g_api, name);
        exit(2);
    }
    return argv[++*i];
}

static void usage(const char *extra_usage)
{
    printf("usage: %s [--width W] [--height H] [--frames N] [--vsync 0|1]\n"
           "          [--fullscreen | --borderless | --offscreen] [--timeout S] [--dpiaware 0|1]\n"
           "          [--no-readback]%s%s\n"
           "  Renders an animated triangle, prints key=value results, then PASS/FAIL.\n",
           g_prog, extra_usage ? "\n          " : "", extra_usage ? extra_usage : "");
}

static DWORD WINAPI watchdog_thread(void *arg)
{
    (void)arg;
    if (WaitForSingleObject(g_watchdog_done, (DWORD)g_timeout_s * 1000u) == WAIT_TIMEOUT) {
        printf("FAIL %s timeout: no result after %d s (hung?)\n", g_api, g_timeout_s);
        fflush(stdout);
        tri_restore_display_mode();
        TerminateProcess(GetCurrentProcess(), 3);
        return 0;
    }
    /* Results were printed. If teardown hangs, end the process anyway. */
    Sleep(10000);
    printf("WARN %s hung during shutdown; terminated\n", g_api);
    fflush(stdout);
    tri_restore_display_mode();
    TerminateProcess(GetCurrentProcess(), 4);
    return 0;
}

static void set_dpi_awareness(int aware)
{
    typedef BOOL (WINAPI *SetProcessDpiAwarenessContext_fn)(HANDLE);
    typedef BOOL (WINAPI *SetProcessDPIAware_fn)(void);
    HMODULE u = GetModuleHandleA("user32.dll");
    SetProcessDpiAwarenessContext_fn f1;
    SetProcessDPIAware_fn f2;

    if (!aware) { tri_kv("dpi_awareness", "unaware"); return; }
    f1 = (SetProcessDpiAwarenessContext_fn)(void *)GetProcAddress(u, "SetProcessDpiAwarenessContext");
    if (f1 && f1((HANDLE)(INT_PTR)-4 /* PER_MONITOR_AWARE_V2 */)) { tri_kv("dpi_awareness", "per_monitor_v2"); return; }
    f2 = (SetProcessDPIAware_fn)(void *)GetProcAddress(u, "SetProcessDPIAware");
    if (f2 && f2()) { tri_kv("dpi_awareness", "system"); return; }
    tri_kv("dpi_awareness", "failed");
}

void tri_init(tri_opts *o, const char *api, int argc, char **argv,
              tri_extra_arg_fn extra, const char *extra_usage)
{
    int i;
    const char *v;
    char *slash;
    static char prog[MAX_PATH];

    setvbuf(stdout, NULL, _IOLBF, 4096);
    QueryPerformanceFrequency(&g_freq);
    {
        LARGE_INTEGER c;
        QueryPerformanceCounter(&c);
        g_base = c.QuadPart;
    }
    g_api = api;
    lstrcpynA(prog, argc > 0 ? argv[0] : api, sizeof prog);
    slash = strrchr(prog, '\\');
    if (!slash) slash = strrchr(prog, '/');
    g_prog = slash ? slash + 1 : prog;

    memset(o, 0, sizeof *o);
    o->frames = 300;
    o->vsync = 1;
    o->dpi_aware = 1;
    o->timeout_s = -1;

    for (i = 1; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "--help") || !strcmp(a, "-h") || !strcmp(a, "/?")) { usage(extra_usage); exit(0); }
        else if (!strcmp(a, "--fullscreen")) o->fullscreen = 1;
        else if (!strcmp(a, "--borderless")) o->borderless = 1;
        else if (!strcmp(a, "--offscreen")) o->offscreen = 1;
        else if (!strcmp(a, "--no-readback")) o->no_readback = 1;
        else if ((v = tri_arg_value(argc, argv, &i, "--width"))) { if (!tri_parse_int(v, &o->width) || o->width < 0) goto bad; }
        else if ((v = tri_arg_value(argc, argv, &i, "--height"))) { if (!tri_parse_int(v, &o->height) || o->height < 0) goto bad; }
        else if ((v = tri_arg_value(argc, argv, &i, "--frames"))) { if (!tri_parse_int(v, &o->frames) || o->frames < 1) goto bad; }
        else if ((v = tri_arg_value(argc, argv, &i, "--vsync"))) { if (!tri_parse_int(v, &o->vsync)) goto bad; o->vsync = !!o->vsync; }
        else if ((v = tri_arg_value(argc, argv, &i, "--timeout"))) { if (!tri_parse_int(v, &o->timeout_s) || o->timeout_s < 0) goto bad; }
        else if ((v = tri_arg_value(argc, argv, &i, "--dpiaware"))) { if (!tri_parse_int(v, &o->dpi_aware)) goto bad; }
        else if (extra && extra(argc, argv, &i)) continue;
        else goto bad;
        continue;
    bad:
        fprintf(stderr, "%s: bad argument '%s'\n", g_prog, argv[i]);
        usage(extra_usage);
        printf("FAIL %s bad-args '%s'\n", g_api, argv[i]);
        exit(2);
    }
    if (o->fullscreen + o->borderless + o->offscreen > 1) {
        printf("FAIL %s bad-args --fullscreen, --borderless and --offscreen are exclusive\n", g_api);
        exit(2);
    }
    if (o->timeout_s < 0) o->timeout_s = 30 + o->frames / 20;

    tri_kv("program", "%s", g_prog);
    tri_kv("pointer_size", "%u", (unsigned)sizeof(void *));
    sysinfo_print();
    set_dpi_awareness(o->dpi_aware);

    g_timeout_s = o->timeout_s;
    if (g_timeout_s > 0) {
        HANDLE t;
        g_watchdog_done = CreateEventA(NULL, TRUE, FALSE, NULL);
        t = CreateThread(NULL, 0, watchdog_thread, NULL, 0, NULL);
        if (t) CloseHandle(t);
    }
}

static LRESULT CALLBACK tri_wndproc(HWND h, UINT m, WPARAM w, LPARAM l)
{
    switch (m) {
    case WM_CLOSE: InterlockedExchange(&g_quit, 1); return 0;
    case WM_KEYDOWN: if (w == VK_ESCAPE) InterlockedExchange(&g_quit, 1); break;
    case WM_SIZE: InterlockedExchange(&g_resized, 1); break;
    case WM_ERASEBKGND: return 1;
    case WM_PAINT: ValidateRect(h, NULL); return 0;
    }
    return DefWindowProcA(h, m, w, l);
}

int tri_pump(void)
{
    MSG msg;
    while (PeekMessageA(&msg, NULL, 0, 0, PM_REMOVE)) {
        if (msg.message == WM_QUIT) InterlockedExchange(&g_quit, 1);
        TranslateMessage(&msg);
        DispatchMessageA(&msg);
    }
    return !g_quit;
}

int tri_take_resized(void) { return InterlockedExchange(&g_resized, 0) != 0; }

void tri_client_size(HWND hwnd, int *w, int *h)
{
    RECT r;
    GetClientRect(hwnd, &r);
    *w = r.right - r.left;
    *h = r.bottom - r.top;
}

void tri_print_dpi(HWND hwnd)
{
    typedef UINT (WINAPI *GetDpiForWindow_fn)(HWND);
    GetDpiForWindow_fn f = (GetDpiForWindow_fn)(void *)GetProcAddress(GetModuleHandleA("user32.dll"), "GetDpiForWindow");
    UINT dpi = f ? f(hwnd) : 0;
    if (!dpi) {
        HDC dc = GetDC(hwnd);
        dpi = (UINT)GetDeviceCaps(dc, LOGPIXELSX);
        ReleaseDC(hwnd, dc);
    }
    tri_kv("dpi", "%u", dpi);
}

HWND tri_create_window(tri_opts *o, const char *title)
{
    WNDCLASSA wc;
    HINSTANCE inst = GetModuleHandleA(NULL);
    MONITORINFO mi;
    HMONITOR mon;
    DWORD style, exstyle = WS_EX_APPWINDOW;
    int x, y, w, h, mw, mh;
    HWND hwnd;
    POINT origin = { 0, 0 };

    memset(&wc, 0, sizeof wc);
    wc.style = CS_OWNDC | CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = tri_wndproc;
    wc.hInstance = inst;
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.hIcon = LoadIcon(NULL, IDI_APPLICATION);
    wc.lpszClassName = "wintomac_testapp";
    RegisterClassA(&wc);

    if (o->fullscreen && o->fs_change_display_mode && o->width > 0 && o->height > 0) {
        DEVMODEA dm;
        memset(&dm, 0, sizeof dm);
        dm.dmSize = sizeof dm;
        EnumDisplaySettingsA(NULL, ENUM_CURRENT_SETTINGS, &dm);
        if ((int)dm.dmPelsWidth != o->width || (int)dm.dmPelsHeight != o->height) {
            LONG r;
            dm.dmPelsWidth = (DWORD)o->width;
            dm.dmPelsHeight = (DWORD)o->height;
            dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
            r = ChangeDisplaySettingsA(&dm, CDS_FULLSCREEN);
            if (r != DISP_CHANGE_SUCCESSFUL)
                tri_fail("ChangeDisplaySettings %dx%d failed (%ld)", o->width, o->height, r);
            InterlockedExchange(&g_mode_changed, 1);
            atexit(tri_restore_display_mode);
            tri_kv("display_mode_change", "%dx%d", o->width, o->height);
        }
    }

    mon = MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY);
    memset(&mi, 0, sizeof mi);
    mi.cbSize = sizeof mi;
    GetMonitorInfoA(mon, &mi);
    mw = mi.rcMonitor.right - mi.rcMonitor.left;
    mh = mi.rcMonitor.bottom - mi.rcMonitor.top;
    tri_kv("desktop", "%dx%d", mw, mh);

    if (o->borderless) {
        if (o->width || o->height) tri_kv("note", "--borderless uses the desktop size; --width/--height ignored");
        style = WS_POPUP;
        x = mi.rcMonitor.left; y = mi.rcMonitor.top; w = mw; h = mh;
    } else if (o->fullscreen) {
        style = WS_POPUP;
        exstyle |= WS_EX_TOPMOST;
        w = o->width > 0 ? o->width : mw;
        h = o->height > 0 ? o->height : mh;
        x = mi.rcMonitor.left; y = mi.rcMonitor.top;
    } else if (o->offscreen) {
        /* A non-activating tool window beyond the right edge of the virtual
         * screen: it renders, but never shows up or takes focus (media
         * pre-warm, background canaries). */
        int vx = GetSystemMetrics(SM_XVIRTUALSCREEN), vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        style = WS_POPUP;
        exstyle = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        w = o->width > 0 ? o->width : 320;
        h = o->height > 0 ? o->height : 180;
        x = vx + vw + 64;
        y = mi.rcMonitor.top;
    } else {
        RECT r;
        int cw = o->width > 0 ? o->width : 1280;
        int ch = o->height > 0 ? o->height : 720;
        style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        r.left = 0; r.top = 0; r.right = cw; r.bottom = ch;
        AdjustWindowRectEx(&r, style, FALSE, exstyle);
        w = r.right - r.left;
        h = r.bottom - r.top;
        x = mi.rcWork.left + ((mi.rcWork.right - mi.rcWork.left) - w) / 2;
        y = mi.rcWork.top + ((mi.rcWork.bottom - mi.rcWork.top) - h) / 2;
        if (x < mi.rcWork.left) x = mi.rcWork.left;
        if (y < mi.rcWork.top) y = mi.rcWork.top;
    }

    hwnd = CreateWindowExA(exstyle, wc.lpszClassName, title, style, x, y, w, h, NULL, NULL, inst, NULL);
    if (!hwnd) tri_fail("CreateWindowEx failed (%lu)", GetLastError());
    if (o->offscreen) {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    } else {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    UpdateWindow(hwnd);
    tri_pump();
    tri_client_size(hwnd, &o->width, &o->height);
    tri_kv("mode", "%s", o->fullscreen ? "fullscreen" : o->borderless ? "borderless" : "windowed");
    if (o->offscreen) {
        RECT wr;
        GetWindowRect(hwnd, &wr);
        tri_kv("offscreen", "1 at %ld,%ld", wr.left, wr.top);
    }
    tri_kv("window_client", "%dx%d", o->width, o->height);
    tri_print_dpi(hwnd);
    tri_take_resized();
    return hwnd;
}

void tri_loop_begin(const tri_opts *o)
{
    g_cap = o->frames;
    g_dts = (double *)calloc((size_t)g_cap + 1, sizeof(double));
    g_ndt = 0;
    g_frames = 0;
    g_first_ms = 0;
    g_t0 = g_last = ticks();
}

void tri_frame_done(void)
{
    LONGLONG t = ticks();
    double dt = ticks_to_ms(t - g_last);
    g_last = t;
    if (g_frames == 0) g_first_ms = dt;
    else if (g_dts && g_ndt < g_cap) g_dts[g_ndt++] = dt;
    g_frames++;
}

int tri_frames_done(void) { return g_frames; }
double tri_anim_time(void) { return ticks_to_ms(ticks() - g_t0) / 1000.0; }

void tri_rotation(float rot[4], int w, int h)
{
    double t = tri_anim_time();
    double a = t * 1.5;
    rot[0] = (float)cos(a);
    rot[1] = (float)sin(a);
    rot[2] = (w > 0 && h > 0) ? (float)h / (float)w : 1.0f;
    rot[3] = (float)t;
}

static int cmp_double(const void *a, const void *b)
{
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

const char *tri_readback_tag(const tri_opts *o, int frame)
{
    if (o->no_readback) return NULL;
    if (frame == 0) return "first";
    if (frame == o->frames - 1) return "last";
    return NULL;
}

static int near8(unsigned c, unsigned want, int tol)
{
    int d = (int)(c & 0xff) - (int)(want & 0xff);
    return d <= tol && d >= -tol;
}

static int near_rgb(unsigned c, unsigned want, int tol)
{
    return near8(c >> 16, want >> 16, tol) && near8(c >> 8, want >> 8, tol) && near8(c, want, tol);
}

unsigned tri_rgb8(float r, float g, float b)
{
    float v[3] = { r, g, b };
    unsigned out = 0;
    int i;
    for (i = 0; i < 3; i++) {
        float x = v[i] < 0 ? 0 : v[i] > 1 ? 1 : v[i];
        out = (out << 8) | (unsigned)(x * 255.0f + 0.5f);
    }
    return out;
}

unsigned tri_srgb_to_linear_rgb(unsigned rgb)
{
    unsigned out = 0;
    int i;
    for (i = 2; i >= 0; i--) {
        double c = (double)((rgb >> (8 * i)) & 0xff) / 255.0;
        double l = c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
        out = (out << 8) | (unsigned)(l * 255.0 + 0.5);
    }
    return out;
}

void tri_readback_check(const char *tag, unsigned center, unsigned corner, unsigned clear)
{
    char key[64];
    int ok;
    center &= 0xffffff;
    corner &= 0xffffff;
    clear &= 0xffffff;
    ok = near_rgb(center, 0x555555, 35) && near_rgb(corner, clear, 12);
    snprintf(key, sizeof key, "readback_%s", tag);
    tri_kv(key, "center=0x%06x corner=0x%06x expect_center~0x555555 expect_corner=0x%06x %s",
           center, corner, clear, ok ? "ok" : "MISMATCH");
    g_readbacks++;
    if (!ok) g_readback_fail++;
}

void tri_report(const tri_opts *o, const char *adapter, int w, int h)
{
    double total = ticks_to_ms(g_last - g_t0) / 1000.0, sum = 0, avg, p50, p99, mn, mx;
    int i;

    if (!o->no_readback) {
        tri_kv("readback_checks", "%d", g_readbacks);
        if (g_readback_fail)
            tri_fail("back-buffer readback mismatch in %d of %d checks (nothing drawn?)",
                     g_readback_fail, g_readbacks);
        if (!g_readbacks) tri_fail("no back-buffer readback ran (no frame drawn?)");
    }

    if (g_ndt > 0) {
        for (i = 0; i < g_ndt; i++) sum += g_dts[i];
        avg = sum / g_ndt;
        qsort(g_dts, (size_t)g_ndt, sizeof(double), cmp_double);
        mn = g_dts[0];
        mx = g_dts[g_ndt - 1];
        p50 = g_dts[(g_ndt - 1) / 2];
        i = (int)ceil(0.99 * g_ndt) - 1;
        if (i < 0) i = 0;
        p99 = g_dts[i];
    } else {
        avg = p50 = p99 = mn = mx = g_first_ms;
    }

    tri_kv("api", "%s", g_api);
    tri_kv("adapter", "%s", adapter && *adapter ? adapter : "unknown");
    tri_kv("resolution", "%dx%d", w, h);
    tri_kv("vsync", "%d", o->vsync);
    tri_kv("frames", "%d", g_frames);
    tri_kv("frames_requested", "%d", o->frames);
    if (g_frames < o->frames) tri_kv("note", "stopped early by user");
    tri_kv("first_frame_ms", "%.3f", g_first_ms);
    tri_kv("avg_ms", "%.3f", avg);
    tri_kv("p50_ms", "%.3f", p50);
    tri_kv("p99_ms", "%.3f", p99);
    tri_kv("min_ms", "%.3f", mn);
    tri_kv("max_ms", "%.3f", mx);
    tri_kv("fps", "%.1f", avg > 0 ? 1000.0 / avg : 0.0);
    tri_kv("total_s", "%.3f", total);
    printf("PASS %s\n", g_api);
    fflush(stdout);
    g_fail_cleanup = NULL;
    if (g_watchdog_done) SetEvent(g_watchdog_done);
}
