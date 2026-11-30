/* fakegame.exe / fakegame32.exe: the "game" fakesetup installs (WP-4.4a, for WP-4.7's
 * prefix_installer_flow). Also usable on its own.
 *
 * A plain GDI window titled "Fake Game" (no graphics API, so it needs no renderer) that reports
 * how it was started: its own path, its working directory, its command line and every argument.
 * That is what an installer test checks after "the installed app launches from the library":
 * the exe the library picked (module=, a D:\ path in a Scoped prefix), the working directory a
 * goggame playTask names (cwd=) and the arguments it carries (arg[i]=).
 *
 *   --seconds N      keep the window up about N seconds, then exit (default 5; 0 = until closed)
 *   --exit N         exit code at the end (default 0)
 *   --key-prefix P   print every key as P<key> (`game_arg[2]=`, `game_os_version=`); P is
 *                    letters, digits and `_`. fakesetup's /LAUNCH passes `--key-prefix game_`:
 *                    the game then shares the installer's log, and both print app=, pid=,
 *                    cmdline=, window= and the sysinfo lines
 *   anything else    is only reported (arg[i]=), never rejected: installers and launchers pass
 *                    their own arguments
 *
 * Keys: app=fakegame, ptr_bits, pid, module (its own path), cwd, cmdline, argc (arguments after
 * the program name), arg[1]=... (every argument, its own flags included), the sysinfo lines,
 * window=<w>x<h>, then ran_ms, `note=stopped early by user` when the window was closed, and
 * PASS fakegame (never prefixed: it is the verdict, not a key). Strings are printed as UTF-8.
 * No key repeats one `wintomac run --exe` prints before the program's lines (`exe`, `elapsed_ms`;
 * interfaces/cli.md), so `sed -n 's/^key=//p'` on run's output reads one value.
 */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#include "sysinfo.h"

static volatile LONG g_closed;

static const char *utf8(const WCHAR *w)
{
    static char buf[4][4096];
    static int idx;
    char *b = buf[idx++ & 3];
    if (!WideCharToMultiByte(CP_UTF8, 0, w, -1, b, (int)sizeof buf[0], NULL, NULL))
        strcpy(b, "?");
    return b;
}

static LRESULT CALLBACK wndproc(HWND h, UINT m, WPARAM w, LPARAM l)
{
    switch (m) {
    case WM_CLOSE:
        InterlockedExchange(&g_closed, 1);
        DestroyWindow(h);
        return 0;
    case WM_KEYDOWN:
        if (w == VK_ESCAPE) {
            InterlockedExchange(&g_closed, 1);
            DestroyWindow(h);
        }
        return 0;
    case WM_PAINT: {
        PAINTSTRUCT ps;
        RECT r;
        HDC dc = BeginPaint(h, &ps);
        HBRUSH bg = CreateSolidBrush(RGB(0x20, 0x30, 0x48));
        GetClientRect(h, &r);
        FillRect(dc, &r, bg);
        DeleteObject(bg);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, RGB(0xf0, 0xf0, 0xf0));
        DrawTextW(dc, L"wintomac fake game", -1, &r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        EndPaint(h, &ps);
        return 0;
    }
    }
    return DefWindowProcW(h, m, w, l);
}

static int parse_int(const WCHAR *s, int *out)
{
    WCHAR *e;
    long v;
    if (!s || !*s)
        return 0;
    v = wcstol(s, &e, 10);
    if (*e)
        return 0;
    *out = (int)v;
    return 1;
}

/* A --key-prefix value: up to 32 letters, digits or `_` (so `P<key>` is still a key). */
static int key_prefix(const WCHAR *s, char *out)
{
    size_t n = 0;
    for (; *s; s++) {
        if (n >= 32 || !((*s >= L'a' && *s <= L'z') || (*s >= L'A' && *s <= L'Z') || (*s >= L'0' && *s <= L'9') ||
                         *s == L'_'))
            return 0;
        out[n++] = (char)*s;
    }
    out[n] = 0;
    return 1;
}

int wmain(int argc, WCHAR **argv)
{
    int seconds = 5, exit_code = 0, i;
    char kp[33] = "";
    WCHAR path[MAX_PATH * 2], cwd[MAX_PATH * 2];
    WNDCLASSW wc;
    HWND hwnd;
    RECT r = { 0, 0, 640, 360 };
    ULONGLONG start, limit_ms;

    setvbuf(stdout, NULL, _IOLBF, 4096);
    for (i = 1; i < argc; i++) {
        if (!wcscmp(argv[i], L"--seconds") && i + 1 < argc && parse_int(argv[i + 1], &seconds) && seconds >= 0)
            i++;
        else if (!wcscmp(argv[i], L"--exit") && i + 1 < argc && parse_int(argv[i + 1], &exit_code))
            i++;
        else if (!wcscmp(argv[i], L"--key-prefix") && i + 1 < argc && key_prefix(argv[i + 1], kp))
            i++;
    }

    path[0] = cwd[0] = 0;
    GetModuleFileNameW(NULL, path, MAX_PATH * 2);
    GetCurrentDirectoryW(MAX_PATH * 2, cwd);
    printf("%sapp=fakegame\n", kp);
    printf("%sptr_bits=%u\n", kp, (unsigned)(sizeof(void *) * 8));
    printf("%spid=%lu\n", kp, (unsigned long)GetCurrentProcessId());
    printf("%smodule=%s\n", kp, utf8(path));
    printf("%scwd=%s\n", kp, utf8(cwd));
    printf("%scmdline=%s\n", kp, utf8(GetCommandLineW()));
    printf("%sargc=%d\n", kp, argc - 1);
    for (i = 1; i < argc; i++)
        printf("%sarg[%d]=%s\n", kp, i, utf8(argv[i]));
    sysinfo_print_prefixed(kp);
    fflush(stdout);

    memset(&wc, 0, sizeof wc);
    wc.lpfnWndProc = wndproc;
    wc.hInstance = GetModuleHandleW(NULL);
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.hIcon = LoadIcon(NULL, IDI_APPLICATION);
    wc.lpszClassName = L"wintomac_fakegame";
    RegisterClassW(&wc);
    AdjustWindowRect(&r, WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, FALSE);
    hwnd = CreateWindowExW(WS_EX_APPWINDOW, wc.lpszClassName, L"Fake Game",
                           WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, CW_USEDEFAULT, CW_USEDEFAULT,
                           r.right - r.left, r.bottom - r.top, NULL, NULL, wc.hInstance, NULL);
    if (!hwnd) {
        printf("FAIL fakegame CreateWindowEx error %lu\n", (unsigned long)GetLastError());
        return 1;
    }
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    UpdateWindow(hwnd);
    GetClientRect(hwnd, &r);
    printf("%swindow=%ldx%ld\n", kp, r.right - r.left, r.bottom - r.top);
    fflush(stdout);

    start = GetTickCount64();
    limit_ms = (ULONGLONG)seconds * 1000u;
    while (!g_closed && (!seconds || GetTickCount64() - start < limit_ms)) {
        MSG msg;
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT)
                InterlockedExchange(&g_closed, 1);
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, 50, QS_ALLINPUT);
    }
    printf("%sran_ms=%llu\n", kp, (unsigned long long)(GetTickCount64() - start));
    if (g_closed)
        printf("%snote=stopped early by user\n", kp);
    else
        DestroyWindow(hwnd);
    printf("PASS fakegame\n");
    fflush(stdout);
    return exit_code;
}
