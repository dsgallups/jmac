/* ddrawtri32.exe: a windowed 2D DirectDraw program, drawing as a DirectDraw game draws.
 *
 * Adopted by WP-4.4a from wp/4.1-self-healing-backends (crates/wtm-it/tests/select_support/
 * ddrawtri.c, WP-4.1's select_cncddraw case), so the select_ cases run testapps/bin/ddrawtri32.exe
 * instead of building it in the case. i686 only: DirectDraw titles are 32-bit, and cnc-ddraw ships
 * a 32-bit ddraw.dll.
 *
 * DDSCL_NORMAL only: it never asks for exclusive mode or a display mode, so no run can change the
 * Mac's display mode. ddraw.dll is loaded by name (the scan sees `ddraw.dll` in .rdata, so the
 * planner gives it the DirectDraw row), and the program reports which ddraw.dll answered.
 *
 * Each frame fills a W x H offscreen surface (320x180 by default) with Blt(DDBLT_COLORFILL), reads
 * its centre pixel back with Lock at the first and last frame, and blits it to the window's
 * primary surface through a clipper. Prints key=value lines, then PASS ddraw / FAIL ddraw <why>:
 *   app=ddrawtri ptr_bits=32, and the *tri header: program, pointer_size, the sysinfo lines
 *   (os_version, wine_version, ...), dpi_awareness, desktop, mode=windowed, window_client, dpi
 *   ddraw_module=<path of the ddraw.dll that loaded>
 *   ddraw_impl=cnc-ddraw|other      (cnc-ddraw exports GameHandlesClose and DDIsWindowed)
 *   ddraw_windowed=0|1              (cnc-ddraw's DDIsWindowed(); 1 for other implementations)
 *   bpp=<n> readback_first=<hex> want=<hex> ok|MISMATCH, readback_last=..., readback_checks=<n>
 *   the *tri results: api=ddraw, adapter, resolution, vsync, frames, frames_requested,
 *   first_frame_ms, avg_ms, p50_ms, p99_ms, min_ms, max_ms, fps, total_s (frame times between
 *   consecutive blits to the primary)
 *
 * Flags, the windowed subset of the *tri flags (testapps/README.md) with this program's defaults:
 *   --frames N (120), --width W --height H (320x180; the window's client area and the surface),
 *   --vsync 0|1 (0: paced by --sleep-ms only; 1 adds WaitForVerticalBlank before each blit),
 *   --dpiaware 0|1 (0: DPI-unaware, as DirectDraw games are), --no-readback, --timeout S (watchdog,
 *   30 + frames/20; 0 disables it), and its own --sleep-ms N (16). --name=value works too.
 *   --fullscreen, --borderless and --offscreen are bad arguments: this program is windowed
 *   DDSCL_NORMAL only. Closing the window ends the loop early: `note=stopped early by user`, and
 *   the readbacks that ran decide the verdict.
 * Exit codes: 0 PASS, 1 FAIL, 2 bad arguments, 3 watchdog timeout (testapps/README.md).
 */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <ddraw.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include "sysinfo.h"

typedef HRESULT(WINAPI *create_fn)(GUID *, LPDIRECTDRAW *, IUnknown *);
typedef BOOL(WINAPI *is_windowed_fn)(void);

/* IID_IDirectDraw7, for GetDeviceIdentifier (adapter=); local, so no dxguid import library. */
static const GUID iid_ddraw7 = {0x15e65ec0, 0x3b9c, 0x11d2, {0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b}};

static HANDLE g_watchdog_done;
static int g_timeout_s;

static DWORD WINAPI watchdog_thread(void *arg)
{
    (void)arg;
    if (WaitForSingleObject(g_watchdog_done, (DWORD)g_timeout_s * 1000u) == WAIT_TIMEOUT) {
        printf("FAIL ddraw timeout: no result after %d s (hung?)\n", g_timeout_s);
        fflush(stdout);
        TerminateProcess(GetCurrentProcess(), 3);
    }
    return 0;
}

static LRESULT CALLBACK wndproc(HWND h, UINT m, WPARAM w, LPARAM l)
{
    if (m == WM_CLOSE) {
        DestroyWindow(h);
        return 0;
    }
    return DefWindowProcA(h, m, w, l);
}

static DWORD shift_of(DWORD mask)
{
    DWORD s = 0;
    if (!mask)
        return 0;
    while (!(mask & 1)) {
        mask >>= 1;
        s++;
    }
    return s;
}

/* (r, g, b) in 0..255 packed into the surface's pixel format (truncated to each mask's width). */
static DWORD pack(const DDPIXELFORMAT *pf, BYTE r, BYTE g, BYTE b)
{
    if (!(pf->dwFlags & DDPF_RGB))
        return 7; /* a palette index */
    DWORD out = 0;
    DWORD masks[3] = {pf->dwRBitMask, pf->dwGBitMask, pf->dwBBitMask};
    BYTE v[3] = {r, g, b};
    for (int i = 0; i < 3; i++) {
        DWORD s = shift_of(masks[i]);
        DWORD width = 0;
        for (DWORD m = masks[i] >> s; m & 1; m >>= 1)
            width++;
        DWORD c = width >= 8 ? (DWORD)v[i] << (width - 8) : (DWORD)v[i] >> (8 - width);
        out |= (c << s) & masks[i];
    }
    return out;
}

static int readback(LPDIRECTDRAWSURFACE s, DWORD want, DWORD bpp, const char *label, int *checks)
{
    DDSURFACEDESC d;
    memset(&d, 0, sizeof d);
    d.dwSize = sizeof d;
    HRESULT hr = IDirectDrawSurface_Lock(s, NULL, &d, DDLOCK_WAIT | DDLOCK_READONLY, NULL);
    (*checks)++;
    if (FAILED(hr)) {
        printf("%s=lock-failed hr=0x%08lx MISMATCH\n", label, (unsigned long)hr);
        return 0;
    }
    BYTE *row = (BYTE *)d.lpSurface + (d.dwHeight / 2) * d.lPitch;
    BYTE *p = row + (d.dwWidth / 2) * (bpp / 8);
    DWORD got = 0;
    memcpy(&got, p, bpp / 8);
    IDirectDrawSurface_Unlock(s, NULL);
    DWORD mask = bpp >= 32 ? 0xffffffffu : ((1u << bpp) - 1);
    if (bpp == 32)
        mask = 0x00ffffffu; /* the X byte is undefined */
    int ok = (got & mask) == (want & mask);
    printf("%s=%08lx want=%08lx %s\n", label, (unsigned long)(got & mask), (unsigned long)(want & mask),
           ok ? "ok" : "MISMATCH");
    return ok;
}

static int parse_count(const char *s, int *out)
{
    char *e;
    long v;
    if (!s || !*s)
        return 0;
    v = strtol(s, &e, 10);
    if (*e || v < 0 || v > 1000000)
        return 0;
    *out = (int)v;
    return 1;
}

/* `--name value` or `--name=value` at argv[*i]: the value (NULL when argv[*i] is not --name, ""
 * when the value is missing). Advances *i past a separate value. */
static const char *opt_value(int argc, char **argv, int *i, const char *name)
{
    size_t n = strlen(name);
    const char *a = argv[*i];
    if (strncmp(a, name, n) != 0)
        return NULL;
    if (a[n] == '=')
        return a + n + 1;
    if (a[n] != 0)
        return NULL;
    return *i + 1 < argc ? argv[++*i] : "";
}

/* The *tri apps' --dpiaware (common.c set_dpi_awareness); prints dpi_awareness=. */
static void set_dpi_awareness(int aware)
{
    typedef BOOL(WINAPI * ctx_fn)(HANDLE);
    typedef BOOL(WINAPI * aware_fn)(void);
    HMODULE u = GetModuleHandleA("user32.dll");
    ctx_fn f1;
    aware_fn f2;
    if (!aware) {
        printf("dpi_awareness=unaware\n");
        return;
    }
    f1 = u ? (ctx_fn)(void *)GetProcAddress(u, "SetProcessDpiAwarenessContext") : NULL;
    if (f1 && f1((HANDLE)(INT_PTR)-4 /* PER_MONITOR_AWARE_V2 */)) {
        printf("dpi_awareness=per_monitor_v2\n");
        return;
    }
    f2 = u ? (aware_fn)(void *)GetProcAddress(u, "SetProcessDPIAware") : NULL;
    printf("dpi_awareness=%s\n", f2 && f2() ? "system" : "failed");
}

static void print_dpi(HWND hwnd)
{
    typedef UINT(WINAPI * dpi_fn)(HWND);
    dpi_fn f = (dpi_fn)(void *)GetProcAddress(GetModuleHandleA("user32.dll"), "GetDpiForWindow");
    UINT dpi = f ? f(hwnd) : 0;
    if (!dpi) {
        HDC dc = GetDC(hwnd);
        dpi = (UINT)GetDeviceCaps(dc, LOGPIXELSX);
        ReleaseDC(hwnd, dc);
    }
    printf("dpi=%u\n", dpi);
}

static int cmp_double(const void *a, const void *b)
{
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static void usage(void)
{
    printf("usage: ddrawtri32.exe [--frames N] [--width W] [--height H] [--vsync 0|1] [--dpiaware 0|1]\n"
           "          [--no-readback] [--timeout S] [--sleep-ms N]\n"
           "  Windowed DirectDraw (DDSCL_NORMAL): colour-fill blits, a Lock readback, key=value results,\n"
           "  then PASS/FAIL. No --fullscreen, --borderless or --offscreen.\n");
}

int main(int argc, char **argv)
{
    int frames = 120, sleep_ms = 16, timeout_s = -1, width = 0, height = 0, vsync = 0, dpi_aware = 0;
    int no_readback = 0;
    for (int i = 1; i < argc; i++) {
        int ok = 0;
        const char *a = argv[i], *v;
        if (!strcmp(a, "--help") || !strcmp(a, "-h") || !strcmp(a, "/?")) {
            usage();
            return 0;
        } else if (!strcmp(a, "--fullscreen") || !strcmp(a, "--borderless") || !strcmp(a, "--offscreen")) {
            printf("FAIL ddraw bad-args '%s' (windowed DDSCL_NORMAL only: never exclusive mode, a display-mode "
                   "change or a hidden window)\n",
                   a);
            return 2;
        } else if (!strcmp(a, "--no-readback")) {
            no_readback = ok = 1;
        } else if ((v = opt_value(argc, argv, &i, "--frames"))) {
            ok = parse_count(v, &frames) && frames >= 1;
        } else if ((v = opt_value(argc, argv, &i, "--sleep-ms"))) {
            ok = parse_count(v, &sleep_ms);
        } else if ((v = opt_value(argc, argv, &i, "--timeout"))) {
            ok = parse_count(v, &timeout_s);
        } else if ((v = opt_value(argc, argv, &i, "--width"))) {
            ok = parse_count(v, &width) && width <= 16384;
        } else if ((v = opt_value(argc, argv, &i, "--height"))) {
            ok = parse_count(v, &height) && height <= 16384;
        } else if ((v = opt_value(argc, argv, &i, "--vsync"))) {
            ok = parse_count(v, &vsync) && vsync <= 1;
        } else if ((v = opt_value(argc, argv, &i, "--dpiaware"))) {
            ok = parse_count(v, &dpi_aware) && dpi_aware <= 1;
        }
        if (!ok) {
            printf("FAIL ddraw bad-args '%s'\n", a);
            return 2;
        }
    }
    /* 0 = the default size, as for the *tri apps (theirs is 1280x720; this program's 320x180). */
    if (!width)
        width = 320;
    if (!height)
        height = 180;
    setvbuf(stdout, NULL, _IONBF, 0);
    printf("app=ddrawtri\n");
    printf("ptr_bits=%d\n", (int)(sizeof(void *) * 8));
    {
        const char *prog = argc > 0 ? argv[0] : "ddrawtri32.exe";
        const char *slash = strrchr(prog, '\\');
        if (!slash)
            slash = strrchr(prog, '/');
        printf("program=%s\n", slash ? slash + 1 : prog);
    }
    printf("pointer_size=%u\n", (unsigned)sizeof(void *));
    sysinfo_print();
    set_dpi_awareness(dpi_aware);

    g_timeout_s = timeout_s < 0 ? 30 + frames / 20 : timeout_s;
    if (g_timeout_s > 0) {
        HANDLE t;
        g_watchdog_done = CreateEventA(NULL, TRUE, FALSE, NULL);
        t = CreateThread(NULL, 0, watchdog_thread, NULL, 0, NULL);
        if (t)
            CloseHandle(t);
    }

    HMODULE dd = LoadLibraryA("ddraw.dll");
    if (!dd) {
        printf("FAIL ddraw LoadLibrary(ddraw.dll) error %lu\n", (unsigned long)GetLastError());
        return 1;
    }
    char path[MAX_PATH] = {0};
    GetModuleFileNameA(dd, path, MAX_PATH - 1);
    printf("ddraw_module=%s\n", path);
    int cnc = GetProcAddress(dd, "GameHandlesClose") != NULL && GetProcAddress(dd, "DDIsWindowed") != NULL;
    printf("ddraw_impl=%s\n", cnc ? "cnc-ddraw" : "other");

    WNDCLASSA wc;
    memset(&wc, 0, sizeof wc);
    wc.lpfnWndProc = wndproc;
    wc.hInstance = GetModuleHandleA(NULL);
    wc.lpszClassName = "wintomac-ddrawtri";
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    RegisterClassA(&wc);
    {
        POINT origin = {0, 0};
        MONITORINFO mi;
        memset(&mi, 0, sizeof mi);
        mi.cbSize = sizeof mi;
        GetMonitorInfoA(MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY), &mi);
        printf("desktop=%ldx%ld\n", mi.rcMonitor.right - mi.rcMonitor.left, mi.rcMonitor.bottom - mi.rcMonitor.top);
    }
    RECT r = {0, 0, width, height};
    AdjustWindowRect(&r, WS_OVERLAPPEDWINDOW, FALSE);
    HWND hwnd = CreateWindowExA(0, wc.lpszClassName, "wintomac ddrawtri", WS_OVERLAPPEDWINDOW, 40, 40,
                                r.right - r.left, r.bottom - r.top, NULL, NULL, wc.hInstance, NULL);
    if (!hwnd) {
        printf("FAIL ddraw CreateWindow error %lu\n", (unsigned long)GetLastError());
        return 1;
    }
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    UpdateWindow(hwnd);
    {
        RECT c;
        GetClientRect(hwnd, &c);
        printf("mode=windowed\n");
        printf("window_client=%ldx%ld\n", c.right - c.left, c.bottom - c.top);
        print_dpi(hwnd);
    }

    create_fn create = (create_fn)(void *)GetProcAddress(dd, "DirectDrawCreate");
    if (!create) {
        printf("FAIL ddraw no DirectDrawCreate export\n");
        return 1;
    }
    LPDIRECTDRAW ddraw = NULL;
    HRESULT hr = create(NULL, &ddraw, NULL);
    if (FAILED(hr)) {
        printf("FAIL ddraw DirectDrawCreate hr=0x%08lx\n", (unsigned long)hr);
        return 1;
    }
    char adapter[MAX_DDDEVICEID_STRING + 1] = "unknown";
    {
        LPDIRECTDRAW7 dd7 = NULL;
        if (SUCCEEDED(IDirectDraw_QueryInterface(ddraw, &iid_ddraw7, (void **)&dd7)) && dd7) {
            DDDEVICEIDENTIFIER2 ddid;
            memset(&ddid, 0, sizeof ddid);
            if (SUCCEEDED(IDirectDraw7_GetDeviceIdentifier(dd7, &ddid, 0)) && ddid.szDescription[0]) {
                memcpy(adapter, ddid.szDescription, MAX_DDDEVICEID_STRING);
                adapter[MAX_DDDEVICEID_STRING] = 0;
            }
            IDirectDraw7_Release(dd7);
        }
    }
    hr = IDirectDraw_SetCooperativeLevel(ddraw, hwnd, DDSCL_NORMAL);
    if (FAILED(hr)) {
        printf("FAIL ddraw SetCooperativeLevel(DDSCL_NORMAL) hr=0x%08lx\n", (unsigned long)hr);
        return 1;
    }
    int windowed = 1;
    if (cnc) {
        is_windowed_fn is_windowed = (is_windowed_fn)(void *)GetProcAddress(dd, "DDIsWindowed");
        windowed = is_windowed ? (is_windowed() ? 1 : 0) : 1;
    }
    printf("ddraw_windowed=%d\n", windowed);

    DDSURFACEDESC sd;
    memset(&sd, 0, sizeof sd);
    sd.dwSize = sizeof sd;
    sd.dwFlags = DDSD_CAPS;
    sd.ddsCaps.dwCaps = DDSCAPS_PRIMARYSURFACE;
    LPDIRECTDRAWSURFACE primary = NULL, back = NULL;
    hr = IDirectDraw_CreateSurface(ddraw, &sd, &primary, NULL);
    if (FAILED(hr)) {
        printf("FAIL ddraw CreateSurface(primary) hr=0x%08lx\n", (unsigned long)hr);
        return 1;
    }
    LPDIRECTDRAWCLIPPER clip = NULL;
    if (SUCCEEDED(IDirectDraw_CreateClipper(ddraw, 0, &clip, NULL))) {
        IDirectDrawClipper_SetHWnd(clip, 0, hwnd);
        IDirectDrawSurface_SetClipper(primary, clip);
    }
    memset(&sd, 0, sizeof sd);
    sd.dwSize = sizeof sd;
    sd.dwFlags = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;
    sd.ddsCaps.dwCaps = DDSCAPS_OFFSCREENPLAIN;
    sd.dwWidth = (DWORD)width;
    sd.dwHeight = (DWORD)height;
    hr = IDirectDraw_CreateSurface(ddraw, &sd, &back, NULL);
    if (FAILED(hr)) {
        printf("FAIL ddraw CreateSurface(offscreen) hr=0x%08lx\n", (unsigned long)hr);
        return 1;
    }
    DDSURFACEDESC bd;
    memset(&bd, 0, sizeof bd);
    bd.dwSize = sizeof bd;
    IDirectDrawSurface_GetSurfaceDesc(back, &bd);
    DWORD bpp = bd.ddpfPixelFormat.dwRGBBitCount;
    if (!(bd.ddpfPixelFormat.dwFlags & DDPF_RGB))
        bpp = 8;
    printf("bpp=%lu\n", (unsigned long)bpp);
    if (bpp != 8 && bpp != 16 && bpp != 24 && bpp != 32) {
        printf("FAIL ddraw unexpected bpp %lu\n", (unsigned long)bpp);
        return 1;
    }

    int ok = 1, checks = 0, drawn = 0, closed = 0, vsync_wait = vsync;
    /* Frame times between consecutive blits to the primary (the *tri apps time Present). */
    LARGE_INTEGER qpf, q0, qlast, qnow;
    double first_ms = 0, *dts = (double *)calloc((size_t)frames + 1, sizeof(double));
    int ndt = 0;
    if (!dts) {
        printf("FAIL ddraw out of memory\n");
        return 1;
    }
    QueryPerformanceFrequency(&qpf);
    QueryPerformanceCounter(&q0);
    qlast = q0;
    for (int f = 0; f < frames; f++) {
        MSG m;
        while (PeekMessageA(&m, NULL, 0, 0, PM_REMOVE)) {
            if (m.message == WM_QUIT)
                closed = 1;
            TranslateMessage(&m);
            DispatchMessageA(&m);
        }
        if (closed || !IsWindow(hwnd)) {
            closed = 1;
            break;
        }
        BYTE v = (BYTE)(0x40 + (f * 3) % 0x80);
        DWORD colour = pack(&bd.ddpfPixelFormat, v, 0x55, (BYTE)(0xff - v));
        DDBLTFX fx;
        memset(&fx, 0, sizeof fx);
        fx.dwSize = sizeof fx;
        fx.dwFillColor = colour;
        hr = IDirectDrawSurface_Blt(back, NULL, NULL, NULL, DDBLT_COLORFILL | DDBLT_WAIT, &fx);
        if (FAILED(hr)) {
            printf("FAIL ddraw Blt(COLORFILL) hr=0x%08lx\n", (unsigned long)hr);
            return 1;
        }
        if (f == 0 && !no_readback)
            ok &= readback(back, colour, bpp, "readback_first", &checks);
        if (f == frames - 1 && !no_readback)
            ok &= readback(back, colour, bpp, "readback_last", &checks);
        RECT dst;
        GetClientRect(hwnd, &dst);
        POINT tl = {dst.left, dst.top}, br = {dst.right, dst.bottom};
        ClientToScreen(hwnd, &tl);
        ClientToScreen(hwnd, &br);
        RECT screen = {tl.x, tl.y, br.x, br.y};
        if (vsync_wait) {
            HRESULT vh = IDirectDraw_WaitForVerticalBlank(ddraw, DDWAITVB_BLOCKBEGIN, NULL);
            if (FAILED(vh)) {
                /* Reported once; the run goes on paced by --sleep-ms. */
                printf("vsync_wait=failed hr=0x%08lx\n", (unsigned long)vh);
                vsync_wait = 0;
            }
        }
        hr = IDirectDrawSurface_Blt(primary, &screen, back, NULL, DDBLT_WAIT, NULL);
        if (FAILED(hr) && hr != DDERR_SURFACELOST) {
            printf("FAIL ddraw Blt(primary) hr=0x%08lx\n", (unsigned long)hr);
            return 1;
        }
        QueryPerformanceCounter(&qnow);
        {
            double ms = (double)(qnow.QuadPart - qlast.QuadPart) * 1000.0 / (double)qpf.QuadPart;
            if (drawn == 0)
                first_ms = ms;
            else
                dts[ndt++] = ms;
        }
        qlast = qnow;
        drawn++;
        Sleep((DWORD)sleep_ms);
    }
    if (!no_readback)
        printf("readback_checks=%d\n", checks);
    printf("api=ddraw\n");
    printf("adapter=%s\n", adapter);
    printf("resolution=%lux%lu\n", (unsigned long)bd.dwWidth, (unsigned long)bd.dwHeight);
    printf("vsync=%d\n", vsync);
    printf("frames=%d\n", drawn);
    printf("frames_requested=%d\n", frames);
    if (closed)
        printf("note=stopped early by user\n");
    {
        double sum = 0, avg, p50, p99, mn, mx;
        double total = (double)(qlast.QuadPart - q0.QuadPart) / (double)qpf.QuadPart;
        if (ndt > 0) {
            for (int i = 0; i < ndt; i++)
                sum += dts[i];
            avg = sum / ndt;
            qsort(dts, (size_t)ndt, sizeof(double), cmp_double);
            mn = dts[0];
            mx = dts[ndt - 1];
            p50 = dts[(ndt - 1) / 2];
            int k = (int)ceil(0.99 * ndt) - 1;
            p99 = dts[k < 0 ? 0 : k];
        } else {
            avg = p50 = p99 = mn = mx = first_ms;
        }
        printf("first_frame_ms=%.3f\n", first_ms);
        printf("avg_ms=%.3f\n", avg);
        printf("p50_ms=%.3f\n", p50);
        printf("p99_ms=%.3f\n", p99);
        printf("min_ms=%.3f\n", mn);
        printf("max_ms=%.3f\n", mx);
        printf("fps=%.1f\n", avg > 0 ? 1000.0 / avg : 0.0);
        printf("total_s=%.3f\n", total);
    }
    free(dts);
    if (clip)
        IDirectDrawClipper_Release(clip);
    IDirectDrawSurface_Release(back);
    IDirectDrawSurface_Release(primary);
    IDirectDraw_Release(ddraw);
    if (IsWindow(hwnd))
        DestroyWindow(hwnd);
    /* A full run reads back twice; a run the user closed early needs the readbacks that ran. */
    if (!no_readback && (!ok || checks < (closed ? 1 : 2))) {
        printf("FAIL ddraw readback\n");
        return 1;
    }
    printf("PASS ddraw\n");
    if (g_watchdog_done)
        SetEvent(g_watchdog_done);
    return 0;
}
