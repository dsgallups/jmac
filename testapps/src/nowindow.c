/* nowindow.exe / nowindow32.exe: a process that never shows a window (WP-0.4).
 *
 * It prints its sysinfo lines and then sleeps in a loop, printing
 * `nowindow: alive <n>` once per interval, so the supervisor's NoWindow
 * deadline, the stop ladder and the leak sweep have something that is alive
 * but windowless.
 *
 *   --seconds N            exit after about N seconds (default 0 = never)
 *   --interval-ms N        heartbeat interval (default 1000)
 *   --exit N               exit code when --seconds runs out (default 0)
 *   --quiet                no heartbeat lines
 *   --hidden-window WxH    create one top-level WS_OVERLAPPEDWINDOW of W x H
 *                          without WS_VISIBLE, never show it, and pump its
 *                          messages between heartbeats; prints
 *                          `hidden_window=WxH` (WP-4.2 R11: a renderer that
 *                          stalls before ShowWindow, so the NoWindow deadline
 *                          can be checked against a hidden window of a game's
 *                          own size)
 *
 * With --seconds it ends with `PASS nowindow`; otherwise it runs until it is
 * killed. Any other argument is `FAIL nowindow unknown argument`, exit 2.
 *
 * user32.dll is loaded at run time, and only for --hidden-window: the exe
 * imports no USER32.dll, so without the option Wine never loads user32 into
 * it and it stays the windowless control that the T2/T3 timings and the
 * no-window launch cases were measured with. */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "sysinfo.h"

typedef ATOM(WINAPI *RegisterClassA_fn)(const WNDCLASSA *);
typedef HWND(WINAPI *CreateWindowExA_fn)(DWORD, LPCSTR, LPCSTR, DWORD, int, int, int, int, HWND, HMENU,
                                         HINSTANCE, LPVOID);
typedef BOOL(WINAPI *PeekMessageA_fn)(LPMSG, HWND, UINT, UINT, UINT);
typedef BOOL(WINAPI *TranslateMessage_fn)(const MSG *);
typedef LRESULT(WINAPI *DispatchMessageA_fn)(const MSG *);
typedef DWORD(WINAPI *MsgWaitForMultipleObjects_fn)(DWORD, const HANDLE *, BOOL, DWORD, DWORD);
typedef BOOL(WINAPI *DestroyWindow_fn)(HWND);

/* The user32 entry points --hidden-window uses, resolved by load_user32(). */
static struct {
    WNDPROC DefWindowProcA;
    RegisterClassA_fn RegisterClassA;
    CreateWindowExA_fn CreateWindowExA;
    PeekMessageA_fn PeekMessageA;
    TranslateMessage_fn TranslateMessage;
    DispatchMessageA_fn DispatchMessageA;
    MsgWaitForMultipleObjects_fn MsgWaitForMultipleObjects;
    DestroyWindow_fn DestroyWindow;
} U;

/* Loads user32.dll and resolves U; on failure returns the name that failed. */
static const char *load_user32(void)
{
    HMODULE u = LoadLibraryA("user32.dll");
    if (!u)
        return "user32.dll";
#define RESOLVE(f, type)                                       \
    if (!(U.f = (type)(void *)GetProcAddress(u, #f)))          \
        return #f;
    RESOLVE(DefWindowProcA, WNDPROC)
    RESOLVE(RegisterClassA, RegisterClassA_fn)
    RESOLVE(CreateWindowExA, CreateWindowExA_fn)
    RESOLVE(PeekMessageA, PeekMessageA_fn)
    RESOLVE(TranslateMessage, TranslateMessage_fn)
    RESOLVE(DispatchMessageA, DispatchMessageA_fn)
    RESOLVE(MsgWaitForMultipleObjects, MsgWaitForMultipleObjects_fn)
    RESOLVE(DestroyWindow, DestroyWindow_fn)
#undef RESOLVE
    return NULL;
}

/* Parses `WxH` (both 1..16384); 0 on anything else. */
static int parse_size(const char *s, unsigned long *w, unsigned long *h)
{
    char *end;
    *w = strtoul(s, &end, 10);
    if (end == s || (*end != 'x' && *end != 'X'))
        return 0;
    s = end + 1;
    *h = strtoul(s, &end, 10);
    if (end == s || *end)
        return 0;
    return *w >= 1 && *w <= 16384 && *h >= 1 && *h <= 16384;
}

/* Creates the hidden window (U loaded): never WS_VISIBLE, never ShowWindow. No cursor: it is
 * never shown. */
static HWND hidden_window(unsigned long w, unsigned long h)
{
    WNDCLASSA wc;
    HINSTANCE inst = GetModuleHandleA(NULL);
    memset(&wc, 0, sizeof wc);
    wc.lpfnWndProc = U.DefWindowProcA;
    wc.hInstance = inst;
    wc.lpszClassName = "wintomac_nowindow";
    if (!U.RegisterClassA(&wc))
        return NULL;
    return U.CreateWindowExA(0, wc.lpszClassName, "nowindow", WS_OVERLAPPEDWINDOW, CW_USEDEFAULT,
                             CW_USEDEFAULT, (int)w, (int)h, NULL, NULL, inst, NULL);
}

/* Waits `ms`: a plain Sleep without a window; with one, dispatches its messages as they arrive,
 * so a message sent to it (a session end, a close) never waits for the next heartbeat. */
static void wait_ms(HWND hwnd, unsigned long ms)
{
    ULONGLONG until;
    MSG msg;
    if (!hwnd) {
        Sleep(ms);
        return;
    }
    until = GetTickCount64() + ms;
    for (;;) {
        ULONGLONG now;
        while (U.PeekMessageA(&msg, NULL, 0, 0, PM_REMOVE)) {
            U.TranslateMessage(&msg);
            U.DispatchMessageA(&msg);
        }
        now = GetTickCount64();
        if (now >= until)
            return;
        U.MsgWaitForMultipleObjects(0, NULL, FALSE, (DWORD)(until - now), QS_ALLINPUT);
    }
}

int main(int argc, char **argv)
{
    int i, quiet = 0, exit_code = 0;
    unsigned long seconds = 0, interval_ms = 1000, n = 0, win_w = 0, win_h = 0;
    ULONGLONG start, limit_ms;
    HWND hwnd = NULL;

    for (i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--seconds") && i + 1 < argc)
            seconds = strtoul(argv[++i], NULL, 10);
        else if (!strcmp(argv[i], "--interval-ms") && i + 1 < argc)
            interval_ms = strtoul(argv[++i], NULL, 10);
        else if (!strcmp(argv[i], "--exit") && i + 1 < argc)
            exit_code = atoi(argv[++i]);
        else if (!strcmp(argv[i], "--quiet"))
            quiet = 1;
        else if (!strcmp(argv[i], "--hidden-window") && i + 1 < argc) {
            if (!parse_size(argv[++i], &win_w, &win_h)) {
                printf("FAIL nowindow bad --hidden-window %s (want WxH)\n", argv[i]);
                return 2;
            }
        } else {
            printf("FAIL nowindow unknown argument %s\n", argv[i]);
            return 2;
        }
    }
    if (interval_ms == 0)
        interval_ms = 1;

    printf("app=nowindow\n");
    printf("ptr_bits=%u\n", (unsigned)(sizeof(void *) * 8));
    printf("pid=%lu\n", (unsigned long)GetCurrentProcessId());
    sysinfo_print();
    printf("seconds=%lu\n", seconds);
    if (win_w) {
        const char *missing = load_user32();
        if (missing) {
            printf("FAIL nowindow --hidden-window cannot load %s (%lu)\n", missing,
                   (unsigned long)GetLastError());
            fflush(stdout);
            return 1;
        }
        hwnd = hidden_window(win_w, win_h);
        if (!hwnd) {
            printf("FAIL nowindow --hidden-window CreateWindowEx (%lu)\n", (unsigned long)GetLastError());
            fflush(stdout);
            return 1;
        }
        printf("hidden_window=%lux%lu\n", win_w, win_h);
    }
    fflush(stdout);

    start = GetTickCount64();
    limit_ms = (ULONGLONG)seconds * 1000u;
    for (;;) {
        if (seconds && GetTickCount64() - start >= limit_ms)
            break;
        wait_ms(hwnd, interval_ms);
        n++;
        if (!quiet) {
            printf("nowindow: alive %lu\n", n);
            fflush(stdout);
        }
    }
    printf("elapsed_ms=%llu\n", (unsigned long long)(GetTickCount64() - start));
    printf("PASS nowindow\n");
    fflush(stdout);
    if (hwnd)
        U.DestroyWindow(hwnd);
    return exit_code;
}
