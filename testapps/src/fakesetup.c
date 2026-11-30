/* fakesetup.exe / fakesetup32.exe: a fake Inno Setup installer (WP-4.4a, for WP-4.7's
 * `game install-from` and its prefix_installer_flow case).
 *
 * It looks and behaves like an Inno Setup single-file installer where an installer test can see
 * it, and does nothing else:
 *   - the file: the program, then an overlay that starts with a 64-byte setup ID ("Inno Setup Setup
 *     Data (6.4.0) (u)", NUL-padded, where Inno puts its setup data) followed by the payload
 *     (fakegame.exe or fakegame32.exe); the Makefile appends both. Its version resource carries
 *     Inno's "This installation was built with Inno Setup." comment (fakesetup.rc). It has no Inno
 *     loader table, so innoextract cannot read it;
 *   - the command line: Inno's switches, case-insensitive (/SILENT, /VERYSILENT, /SUPPRESSMSGBOXES,
 *     /NORESTART, /SP-, /DIR=<dir>, /LOG[=<file>], /CURRENTUSER, /ALLUSERS); anything else is
 *     reported as ignored[i]=, as Inno ignores it;
 *   - the result: <dir>\FakeGame.exe (the payload), <dir>\unins000.exe (a copy of itself, as Inno's
 *     uninstaller is) with unins000.dat, and the uninstall key
 *     HKLM (or HKCU with /CURRENTUSER) Software\Microsoft\Windows\CurrentVersion\Uninstall\
 *     WintomacFakeGame_is1 with InstallLocation (trailing backslash), DisplayIcon (the exe),
 *     DisplayName "Fake Game", UninstallString, QuietUninstallString and Inno's own values. A 32-bit
 *     installer on 64-bit Windows writes it under WOW6432Node, as a real one does.
 *
 * fakesetup-only switches, for the paths an installer job must handle:
 *   /GOG          GOG-style: the exe goes to <dir>\game\FakeGame.exe, <dir>\goggame-1999999447.info
 *                 names it in playTasks (a non-primary "Settings" task first, then the primary
 *                 one with arguments "--from goggame" and workingDir "game"), DisplayIcon is
 *                 <dir>\goggame-1999999447.ico (written too), the key is 1999999447_is1 and the
 *                 default dir C:\GOG Games\Fake Game. The key then names no exe.
 *   /NOUNINSTKEY  write no uninstall key (with /GOG: only playTasks name the exe; without it: only a
 *                 scan of <dir> finds it, beside the unins000.exe decoy)
 *   /PARTS=N      parts 1..N of a multi-part installer must sit beside it as <stem>-<n>.bin (stem of
 *                 its own file name, e.g. setup-1.bin for setup.exe); a missing one fails (exit 4).
 *                 Without /PARTS every part found is copied. Each lands as <dir>\part-<n>.bin.
 *   /LAUNCH       "launch now": start the installed exe ("--from launch --seconds 20 --key-prefix
 *                 game_", working directory its folder, sharing the installer's stdout/stderr, so
 *                 its lines land in the same log as game_<key>= and never repeat one of the
 *                 installer's keys) and exit without waiting for it: the job must wait for it or
 *                 stop it
 *   /FAILWITH=N   write nothing and exit with code N (an installer that fails)
 *   /UNINSTALL    uninstall (also when its own file name starts with "unins", as unins000.exe):
 *                 remove what unins000.dat beside it lists, then the key; it cannot delete itself
 *
 * Without /VERYSILENT it shows a small progress window for about a second; it never waits for a
 * click and never shows a message box. Exit codes follow Inno's: 0 success, 1 setup failed to
 * initialise (no payload, a bad switch value), 4 failure during the installation; /FAILWITH=N
 * exits N. Output: key=value lines (README), then PASS fakesetup or FAIL fakesetup <reason>; its
 * own lines (not the sysinfo ones) are also appended to the /LOG file. Strings are UTF-8.
 */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#include "sysinfo.h"

#define APP_NAME L"Fake Game"
#define EXE_NAME L"FakeGame.exe"
#define PLAIN_APPID L"WintomacFakeGame"
#define GOG_ID L"1999999447"
#define SETUP_ID_PREFIX "Inno Setup Setup Data ("
#define SETUP_ID_LEN 64
#define UNINSTALL_KEY L"Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\"
#define PATH_CHARS 1024
#define MAX_PARTS 64
#define MAX_IGNORED 32

typedef struct opts {
    int silent; /* 0 none, 1 /SILENT, 2 /VERYSILENT */
    int suppress, norestart, sp_minus, currentuser, gog, nouninstkey, launch, uninstall;
    int parts;    /* /PARTS=N; -1: copy the parts found */
    int failwith; /* /FAILWITH=N; -1: no */
    int log;      /* /LOG or /LOG=<file> */
    const WCHAR *log_file;
    const WCHAR *dir;
    const WCHAR *ignored[MAX_IGNORED]; /* printed as ignored[i]= once the log is open */
    int nignored;
} opts;

static FILE *g_log;
static HWND g_window;

static const char *u8(const WCHAR *w)
{
    static char buf[8][PATH_CHARS * 3];
    static int idx;
    char *b = buf[idx++ & 7];
    if (!WideCharToMultiByte(CP_UTF8, 0, w, -1, b, (int)sizeof buf[0], NULL, NULL))
        strcpy(b, "?");
    return b;
}

static void out(const char *fmt, ...) __attribute__((format(gnu_printf, 1, 2)));
static void out(const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    vprintf(fmt, ap);
    va_end(ap);
    putchar('\n');
    fflush(stdout);
    if (g_log) {
        va_start(ap, fmt);
        vfprintf(g_log, fmt, ap);
        va_end(ap);
        fputc('\n', g_log);
        fflush(g_log);
    }
}

static void fail(int code, const char *fmt, ...) __attribute__((format(gnu_printf, 2, 3), noreturn));
static void fail(int code, const char *fmt, ...)
{
    char buf[2048];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    out("FAIL fakesetup %s", buf);
    if (g_log)
        fclose(g_log);
    ExitProcess((UINT)code);
}

static void pump(void)
{
    MSG m;
    while (PeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
}

static int parse_uint(const WCHAR *s, int *out_v)
{
    WCHAR *e;
    long v;
    if (!s || !*s)
        return 0;
    v = wcstol(s, &e, 10);
    if (*e || v < 0 || v > 255)
        return 0;
    *out_v = (int)v;
    return 1;
}

/* `/NAME` or `/NAME=value` (also `-NAME`), case-insensitive. Returns the value, "" for a bare
 * switch, or NULL when `a` is not that switch. */
static const WCHAR *sw(const WCHAR *a, const WCHAR *name)
{
    size_t n = wcslen(name);
    if (a[0] != L'/' && a[0] != L'-')
        return NULL;
    if (_wcsnicmp(a + 1, name, n) != 0)
        return NULL;
    if (a[1 + n] == 0)
        return L"";
    if (a[1 + n] == L'=')
        return a + 2 + n;
    return NULL;
}

static void parse_args(int argc, WCHAR **argv, opts *o)
{
    int i;
    const WCHAR *v;
    memset(o, 0, sizeof *o);
    o->parts = -1;
    o->failwith = -1;
    for (i = 1; i < argc; i++) {
        const WCHAR *a = argv[i];
        if ((v = sw(a, L"VERYSILENT")) && !*v) o->silent = 2;
        else if ((v = sw(a, L"SILENT")) && !*v) { if (o->silent < 1) o->silent = 1; }
        else if ((v = sw(a, L"SUPPRESSMSGBOXES")) && !*v) o->suppress = 1;
        else if ((v = sw(a, L"NORESTART")) && !*v) o->norestart = 1;
        else if ((v = sw(a, L"SP-")) && !*v) o->sp_minus = 1;
        else if ((v = sw(a, L"CURRENTUSER")) && !*v) o->currentuser = 1;
        else if ((v = sw(a, L"ALLUSERS")) && !*v) o->currentuser = 0;
        else if ((v = sw(a, L"GOG")) && !*v) o->gog = 1;
        else if ((v = sw(a, L"NOUNINSTKEY")) && !*v) o->nouninstkey = 1;
        else if ((v = sw(a, L"LAUNCH")) && !*v) o->launch = 1;
        else if ((v = sw(a, L"UNINSTALL")) && !*v) o->uninstall = 1;
        else if ((v = sw(a, L"DIR")) && *v) o->dir = v;
        else if ((v = sw(a, L"LOG"))) { o->log = 1; o->log_file = *v ? v : NULL; }
        else if ((v = sw(a, L"PARTS")) && *v) {
            if (!parse_uint(v, &o->parts) || o->parts > MAX_PARTS)
                fail(1, "bad-args '%s' (0..%d)", u8(a), MAX_PARTS);
        } else if ((v = sw(a, L"FAILWITH")) && *v) {
            if (!parse_uint(v, &o->failwith))
                fail(1, "bad-args '%s' (0..255)", u8(a));
        } else if (o->nignored < MAX_IGNORED) {
            o->ignored[o->nignored++] = a;
        }
    }
}

/* Appends a line to the unins000.dat text being built. */
static void dat_add(char *dat, size_t *len, size_t cap, const char *fmt, ...) __attribute__((format(gnu_printf, 4, 5)));
static void dat_add(char *dat, size_t *len, size_t cap, const char *fmt, ...)
{
    va_list ap;
    int n;
    va_start(ap, fmt);
    n = vsnprintf(dat + *len, cap - *len, fmt, ap);
    va_end(ap);
    if (n < 0 || (size_t)n >= cap - *len)
        fail(4, "unins000.dat would be too long");
    *len += (size_t)n;
}

/* Strips quotes and turns `/` into `\`. */
static void clean_path(WCHAR *p)
{
    WCHAR *r = p, *w = p;
    for (; *r; r++) {
        if (*r == L'"')
            continue;
        *w++ = *r == L'/' ? L'\\' : *r;
    }
    *w = 0;
}

static int ends_with_slash(const WCHAR *p)
{
    size_t n = wcslen(p);
    return n && p[n - 1] == L'\\';
}

static void join(WCHAR *out_p, const WCHAR *dir, const WCHAR *name)
{
    _snwprintf(out_p, PATH_CHARS, ends_with_slash(dir) ? L"%ls%ls" : L"%ls\\%ls", dir, name);
    out_p[PATH_CHARS - 1] = 0;
}

/* Inno's RemoveBackslashUnlessRoot: `C:\Games\X\` -> `C:\Games\X`, `D:\` stays. */
static void strip_slash_unless_root(WCHAR *p)
{
    size_t n = wcslen(p);
    while (n > 3 && p[n - 1] == L'\\')
        p[--n] = 0;
}

static int is_dir(const WCHAR *p)
{
    DWORD a = GetFileAttributesW(p);
    return a != INVALID_FILE_ATTRIBUTES && (a & FILE_ATTRIBUTE_DIRECTORY);
}

static int ensure_dir(const WCHAR *path)
{
    WCHAR p[PATH_CHARS];
    WCHAR *s;
    if (is_dir(path))
        return 1;
    wcsncpy(p, path, PATH_CHARS - 1);
    p[PATH_CHARS - 1] = 0;
    s = p + (wcslen(p) > 3 && p[1] == L':' ? 3 : 0);
    for (; *s; s++) {
        if (*s == L'\\') {
            *s = 0;
            CreateDirectoryW(p, NULL);
            *s = L'\\';
        }
    }
    CreateDirectoryW(p, NULL);
    return is_dir(path);
}

static int write_file(const WCHAR *path, const void *data, size_t len)
{
    HANDLE h = CreateFileW(path, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    DWORD done = 0;
    int ok;
    if (h == INVALID_HANDLE_VALUE)
        return 0;
    ok = WriteFile(h, data, (DWORD)len, &done, NULL) && done == (DWORD)len;
    CloseHandle(h);
    return ok;
}

static unsigned char *read_file(const WCHAR *path, size_t *len)
{
    HANDLE h = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, NULL, OPEN_EXISTING, 0, NULL);
    LARGE_INTEGER size;
    unsigned char *buf = NULL;
    DWORD got = 0;
    if (h == INVALID_HANDLE_VALUE)
        return NULL;
    if (GetFileSizeEx(h, &size) && size.QuadPart > 0 && size.QuadPart < 512LL * 1024 * 1024) {
        buf = malloc((size_t)size.QuadPart);
        if (buf && (!ReadFile(h, buf, (DWORD)size.QuadPart, &got, NULL) || got != (DWORD)size.QuadPart)) {
            free(buf);
            buf = NULL;
        }
    }
    CloseHandle(h);
    if (buf)
        *len = (size_t)size.QuadPart;
    return buf;
}

static DWORD le32(const unsigned char *p) { return p[0] | p[1] << 8 | p[2] << 16 | (DWORD)p[3] << 24; }
static WORD le16(const unsigned char *p) { return (WORD)(p[0] | p[1] << 8); }

/* The overlay: where the last section's raw data ends. */
static size_t overlay_start(const unsigned char *b, size_t len)
{
    size_t pe, sec, end = 0;
    WORD n, opt, i;
    if (len < 0x40 || b[0] != 'M' || b[1] != 'Z')
        return 0;
    pe = le32(b + 0x3c);
    if (pe + 24 > len || memcmp(b + pe, "PE\0\0", 4) != 0)
        return 0;
    n = le16(b + pe + 6);
    opt = le16(b + pe + 20);
    sec = pe + 24 + opt;
    if (sec + (size_t)n * 40 > len)
        return 0;
    for (i = 0; i < n; i++) {
        const unsigned char *s = b + sec + (size_t)i * 40;
        size_t e = (size_t)le32(s + 20) + le32(s + 16);
        if (le32(s + 16) && e > end)
            end = e;
    }
    return end;
}

/* A 16x16 32-bpp icon, as GOG ships next to the game (goggame-<id>.ico). */
static int write_icon(const WCHAR *path)
{
    unsigned char ico[6 + 16 + 40 + 16 * 16 * 4 + 16 * 4];
    unsigned char *p = ico;
    int x, y;
    memset(ico, 0, sizeof ico);
    p[2] = 1;          /* type: icon */
    p[4] = 1;          /* one image */
    p += 6;
    p[0] = 16;         /* width */
    p[1] = 16;         /* height */
    p[4] = 1;          /* planes */
    p[6] = 32;         /* bits per pixel */
    p[8] = (unsigned char)((40 + 1024 + 64) & 0xff);
    p[9] = (unsigned char)((40 + 1024 + 64) >> 8);
    p[12] = 22;        /* image offset */
    p += 16;
    p[0] = 40;         /* BITMAPINFOHEADER */
    p[4] = 16;         /* width */
    p[8] = 32;         /* height: colour + mask */
    p[12] = 1;         /* planes */
    p[14] = 32;        /* bits per pixel */
    p += 40;
    for (y = 0; y < 16; y++)
        for (x = 0; x < 16; x++, p += 4) {
            p[0] = 0x48;                       /* B */
            p[1] = (unsigned char)(0x30 + 8 * y); /* G */
            p[2] = (unsigned char)(0x20 + 8 * x); /* R */
            p[3] = 0xff;                       /* A */
        }
    return write_file(path, ico, sizeof ico);
}

static int set_sz(HKEY k, const WCHAR *name, const WCHAR *value)
{
    return RegSetValueExW(k, name, 0, REG_SZ, (const BYTE *)value, (DWORD)((wcslen(value) + 1) * sizeof(WCHAR))) ==
           ERROR_SUCCESS;
}

static int set_dword(HKEY k, const WCHAR *name, DWORD value)
{
    return RegSetValueExW(k, name, 0, REG_DWORD, (const BYTE *)&value, sizeof value) == ERROR_SUCCESS;
}

static const char *gog_info =
    "{\n"
    "  \"buildId\": \"52000000000000447\",\n"
    "  \"gameId\": \"1999999447\",\n"
    "  \"language\": \"English\",\n"
    "  \"languages\": [ \"en-US\" ],\n"
    "  \"name\": \"Fake Game\",\n"
    "  \"osBitness\": [ \"%s\" ],\n"
    "  \"playTasks\": [\n"
    "    {\n"
    "      \"arguments\": \"--settings\",\n"
    "      \"category\": \"tool\",\n"
    "      \"languages\": [ \"en-US\" ],\n"
    "      \"name\": \"Fake Game Settings\",\n"
    "      \"path\": \"game\\\\FakeGame.exe\",\n"
    "      \"type\": \"FileTask\",\n"
    "      \"workingDir\": \"game\"\n"
    "    },\n"
    "    {\n"
    "      \"arguments\": \"--from goggame\",\n"
    "      \"category\": \"game\",\n"
    "      \"isPrimary\": true,\n"
    "      \"languages\": [ \"en-US\" ],\n"
    "      \"name\": \"Fake Game\",\n"
    "      \"path\": \"game\\\\FakeGame.exe\",\n"
    "      \"type\": \"FileTask\",\n"
    "      \"workingDir\": \"game\"\n"
    "    }\n"
    "  ],\n"
    "  \"rootGameId\": \"1999999447\",\n"
    "  \"version\": 1\n"
    "}\n";

/* Removes what unins000.dat beside the uninstaller lists: `file=<rel>`, `dir=<rel>`,
 * `root=HKLM|HKCU|none`, `key=<subkey>`. */
static int uninstall(const WCHAR *self)
{
    WCHAR dir[PATH_CHARS], dat[PATH_CHARS], wline[PATH_CHARS], path[PATH_CHARS], *slash;
    char line[PATH_CHARS * 3];
    FILE *f;
    HKEY root = NULL;
    int removed = 0, key_removed = 0;
    WCHAR key[PATH_CHARS] = { 0 };

    out("mode=uninstall");
    wcsncpy(dir, self, PATH_CHARS - 1);
    dir[PATH_CHARS - 1] = 0;
    slash = wcsrchr(dir, L'\\');
    if (slash)
        slash[1] = 0;
    join(dat, dir, L"unins000.dat");
    f = _wfopen(dat, L"rb");
    if (!f)
        fail(1, "no unins000.dat beside the uninstaller (%s)", u8(dat));
    while (fgets(line, sizeof line, f)) {
        size_t n = strlen(line);
        while (n && (line[n - 1] == '\n' || line[n - 1] == '\r'))
            line[--n] = 0;
        if (!MultiByteToWideChar(CP_UTF8, 0, line, -1, wline, PATH_CHARS))
            continue;
        if (!wcsncmp(wline, L"file=", 5)) {
            join(path, dir, wline + 5);
            if (DeleteFileW(path))
                out("removed[%d]=%s", removed++, u8(wline + 5));
            else
                out("remove_failed=%s error %lu", u8(wline + 5), (unsigned long)GetLastError());
        } else if (!wcsncmp(wline, L"dir=", 4)) {
            join(path, dir, wline + 4);
            RemoveDirectoryW(path);
        } else if (!wcscmp(wline, L"root=HKLM")) {
            root = HKEY_LOCAL_MACHINE;
        } else if (!wcscmp(wline, L"root=HKCU")) {
            root = HKEY_CURRENT_USER;
        } else if (!wcsncmp(wline, L"key=", 4)) {
            wcsncpy(key, wline + 4, PATH_CHARS - 1);
        }
    }
    fclose(f);
    if (root && key[0])
        key_removed = RegDeleteKeyW(root, key) == ERROR_SUCCESS;
    out("uninstall_key_removed=%d", key_removed);
    DeleteFileW(dat);
    out("left=unins000.exe");
    out("PASS fakesetup");
    if (g_log)
        fclose(g_log);
    return 0;
}

int wmain(int argc, WCHAR **argv)
{
    opts o;
    WCHAR self[PATH_CHARS], selfdir[PATH_CHARS], stem[PATH_CHARS], dir[PATH_CHARS];
    WCHAR exe[PATH_CHARS], exedir[PATH_CHARS], path[PATH_CHARS], name[64], tmp[PATH_CHARS];
    WCHAR *slash, *dot;
    unsigned char *image;
    size_t image_len = 0, overlay, payload_len;
    const unsigned char *payload;
    char setup_id[SETUP_ID_LEN + 1];
    char dat[8192];
    size_t datlen = 0;
    int n, parts = 0;
    BOOL wow64 = FALSE;
    const WCHAR *appid;
    HKEY root = HKEY_LOCAL_MACHINE;

    setvbuf(stdout, NULL, _IOLBF, 4096);
    GetModuleFileNameW(NULL, self, PATH_CHARS);
    wcscpy(selfdir, self);
    slash = wcsrchr(selfdir, L'\\');
    if (slash)
        slash[1] = 0;
    wcscpy(stem, wcsrchr(self, L'\\') ? wcsrchr(self, L'\\') + 1 : self);
    dot = wcsrchr(stem, L'.');
    if (dot)
        *dot = 0;

    parse_args(argc, argv, &o);
    if (o.log) {
        if (o.log_file) {
            wcsncpy(tmp, o.log_file, PATH_CHARS - 1);
            tmp[PATH_CHARS - 1] = 0;
        } else {
            WCHAR t[PATH_CHARS];
            GetTempPathW(PATH_CHARS, t);
            join(tmp, t, L"Setup Log fakesetup.txt");
        }
        clean_path(tmp);
        g_log = _wfopen(tmp, L"ab");
    }
    out("app=fakesetup");
    out("ptr_bits=%u", (unsigned)(sizeof(void *) * 8));
    out("pid=%lu", (unsigned long)GetCurrentProcessId());
    out("installer_exe=%s", u8(self));
    out("cmdline=%s", u8(GetCommandLineW()));
    for (n = 0; n < o.nignored; n++)
        out("ignored[%d]=%s", n, u8(o.ignored[n]));
    if (o.log)
        out("log=%s%s", u8(tmp), g_log ? "" : " (cannot open)");
    sysinfo_print();
    if (IsWow64Process(GetCurrentProcess(), &wow64))
        out("wow64=%d", wow64 ? 1 : 0);

    if (o.uninstall || !_wcsnicmp(stem, L"unins", 5))
        return uninstall(self);

    out("mode=install");
    out("silent=%s", o.silent == 2 ? "verysilent" : o.silent == 1 ? "silent" : "none");
    out("suppressmsgboxes=%d", o.suppress);
    out("norestart=%d", o.norestart);
    out("sp_minus=%d", o.sp_minus);
    out("scope=%s", o.currentuser ? "currentuser" : "allusers");
    out("gog=%d", o.gog);
    if (o.failwith >= 0) {
        out("failwith=%d", o.failwith);
        fail(o.failwith, "asked to fail (/FAILWITH=%d); nothing written", o.failwith);
    }

    /* The payload, from the overlay the Makefile appended. */
    image = read_file(self, &image_len);
    if (!image)
        fail(1, "cannot read its own file %s (error %lu)", u8(self), (unsigned long)GetLastError());
    overlay = overlay_start(image, image_len);
    if (!overlay || image_len < overlay + SETUP_ID_LEN + 2 ||
        memcmp(image + overlay, SETUP_ID_PREFIX, strlen(SETUP_ID_PREFIX)) != 0)
        fail(1, "no setup data after the program (build it with `make -C testapps`, which appends it)");
    memcpy(setup_id, image + overlay, SETUP_ID_LEN);
    setup_id[SETUP_ID_LEN] = 0;
    payload = image + overlay + SETUP_ID_LEN;
    payload_len = image_len - overlay - SETUP_ID_LEN;
    if (payload[0] != 'M' || payload[1] != 'Z')
        fail(1, "the setup data holds no program");
    out("setup_id=%s", setup_id);
    out("payload_bytes=%lu", (unsigned long)payload_len);

    /* The target directory: /DIR=, else Inno's {autopf}\<name> (GOG: C:\GOG Games\<name>). */
    if (o.dir) {
        wcsncpy(tmp, o.dir, PATH_CHARS - 1);
        tmp[PATH_CHARS - 1] = 0;
    } else if (o.gog) {
        wcscpy(tmp, L"C:\\GOG Games\\" APP_NAME);
    } else {
        WCHAR base[PATH_CHARS];
        if (!ExpandEnvironmentStringsW(o.currentuser ? L"%LOCALAPPDATA%\\Programs" : L"%ProgramFiles%", base,
                                       PATH_CHARS))
            fail(1, "cannot expand the default directory");
        join(tmp, base, APP_NAME);
    }
    clean_path(tmp);
    if (!GetFullPathNameW(tmp, PATH_CHARS, dir, NULL))
        fail(1, "bad directory %s", u8(tmp));
    strip_slash_unless_root(dir);
    out("dir=%s", u8(dir));
    out("dir_source=%s", o.dir ? "arg" : "default");

    if (o.silent < 2) {
        g_window = CreateWindowExW(WS_EX_APPWINDOW, L"STATIC", APP_NAME L" Setup - Installing...",
                                   WS_OVERLAPPED | WS_CAPTION | WS_VISIBLE | SS_CENTER, CW_USEDEFAULT, CW_USEDEFAULT,
                                   420, 120, NULL, NULL, GetModuleHandleW(NULL), NULL);
        pump();
    }
    out("window=%d", g_window ? 1 : 0);

    /* Multi-part installers: <stem>-<n>.bin beside the installer (Inno's disk slices). */
    for (n = 1; n <= MAX_PARTS; n++) {
        _snwprintf(name, 64, L"%ls-%d.bin", stem, n);
        name[63] = 0;
        join(path, selfdir, name);
        if (GetFileAttributesW(path) == INVALID_FILE_ATTRIBUTES) {
            if (o.parts > 0 && n <= o.parts)
                fail(4, "part %d of %d is missing: %s", n, o.parts, u8(path));
            break;
        }
        out("part[%d]=%s", n, u8(path));
        parts = n;
    }
    out("parts=%d", parts);

    appid = o.gog ? GOG_ID : PLAIN_APPID;
    if (!ensure_dir(dir))
        fail(4, "cannot create %s (error %lu)", u8(dir), (unsigned long)GetLastError());
    if (o.gog) {
        join(exedir, dir, L"game");
        if (!ensure_dir(exedir))
            fail(4, "cannot create %s (error %lu)", u8(exedir), (unsigned long)GetLastError());
    } else {
        wcscpy(exedir, dir);
    }
    join(exe, exedir, EXE_NAME);
    if (!write_file(exe, payload, payload_len))
        fail(4, "cannot write %s (error %lu)", u8(exe), (unsigned long)GetLastError());
    dat_add(dat, &datlen, sizeof dat, "file=%s%s\n", o.gog ? "game\\" : "", u8(EXE_NAME));
    out("installed_exe=%s", u8(exe));
    out("play_args=%s", o.gog ? "--from goggame" : "");
    pump();

    for (n = 1; n <= parts; n++) {
        WCHAR src[PATH_CHARS];
        _snwprintf(name, 64, L"%ls-%d.bin", stem, n);
        name[63] = 0;
        join(src, selfdir, name);
        _snwprintf(name, 64, L"part-%d.bin", n);
        name[63] = 0;
        join(path, dir, name);
        if (!CopyFileW(src, path, FALSE))
            fail(4, "cannot copy %s to %s (error %lu)", u8(src), u8(path), (unsigned long)GetLastError());
        dat_add(dat, &datlen, sizeof dat, "file=%s\n", u8(name));
    }

    if (o.gog) {
        char info[2048];
        int len = snprintf(info, sizeof info, gog_info, sizeof(void *) == 8 ? "64" : "32");
        join(path, dir, L"goggame-" GOG_ID L".info");
        if (len <= 0 || !write_file(path, info, (size_t)len))
            fail(4, "cannot write %s (error %lu)", u8(path), (unsigned long)GetLastError());
        out("goggame_info=%s", u8(path));
        dat_add(dat, &datlen, sizeof dat, "file=goggame-%s.info\n", u8(GOG_ID));
        join(path, dir, L"goggame-" GOG_ID L".ico");
        if (!write_icon(path))
            fail(4, "cannot write %s (error %lu)", u8(path), (unsigned long)GetLastError());
        dat_add(dat, &datlen, sizeof dat, "file=goggame-%s.ico\ndir=game\n", u8(GOG_ID));
    }

    /* The uninstaller: a copy of the installer, as Inno's unins000.exe is. */
    join(path, dir, L"unins000.exe");
    if (!CopyFileW(self, path, FALSE))
        fail(4, "cannot copy the uninstaller to %s (error %lu)", u8(path), (unsigned long)GetLastError());
    out("uninstaller=%s", u8(path));

    if (o.nouninstkey) {
        out("uninstall_key=none");
        dat_add(dat, &datlen, sizeof dat, "root=none\n");
    } else {
        WCHAR key[PATH_CHARS], value[PATH_CHARS], quoted[PATH_CHARS];
        HKEY k;
        SYSTEMTIME st;
        LONG r;
        int ok = 1;
        if (o.currentuser)
            root = HKEY_CURRENT_USER;
        _snwprintf(key, PATH_CHARS, L"%ls%ls_is1", UNINSTALL_KEY, appid);
        key[PATH_CHARS - 1] = 0;
        r = RegCreateKeyExW(root, key, 0, NULL, 0, KEY_WRITE, NULL, &k, NULL);
        if (r != ERROR_SUCCESS)
            fail(4, "RegCreateKeyEx %s failed (%ld)", u8(key), (long)r);
        _snwprintf(quoted, PATH_CHARS, L"\"%ls\"", path);
        quoted[PATH_CHARS - 1] = 0;
        ok &= set_sz(k, L"Inno Setup: Setup Version", L"6.4.0");
        ok &= set_sz(k, L"Inno Setup: App Path", dir);
        ok &= set_sz(k, L"Inno Setup: Language", L"english");
        _snwprintf(value, PATH_CHARS, ends_with_slash(dir) ? L"%ls" : L"%ls\\", dir);
        value[PATH_CHARS - 1] = 0;
        ok &= set_sz(k, L"InstallLocation", value);
        ok &= set_sz(k, L"DisplayName", APP_NAME);
        if (o.gog)
            join(value, dir, L"goggame-" GOG_ID L".ico");
        else
            wcscpy(value, exe);
        ok &= set_sz(k, L"DisplayIcon", value);
        ok &= set_sz(k, L"UninstallString", quoted);
        _snwprintf(value, PATH_CHARS, L"%ls /SILENT", quoted);
        value[PATH_CHARS - 1] = 0;
        ok &= set_sz(k, L"QuietUninstallString", value);
        ok &= set_sz(k, L"DisplayVersion", L"1.0");
        ok &= set_sz(k, L"Publisher", o.gog ? L"GOG.com" : L"wintomac test apps");
        GetLocalTime(&st);
        _snwprintf(value, PATH_CHARS, L"%04u%02u%02u", st.wYear, st.wMonth, st.wDay);
        value[PATH_CHARS - 1] = 0;
        ok &= set_sz(k, L"InstallDate", value);
        ok &= set_dword(k, L"NoModify", 1);
        ok &= set_dword(k, L"NoRepair", 1);
        ok &= set_dword(k, L"EstimatedSize", (DWORD)((payload_len + image_len + 1023) / 1024));
        RegCloseKey(k);
        if (!ok)
            fail(4, "RegSetValueEx under %s failed", u8(key));
        out("uninstall_key=%s\\%s", o.currentuser ? "HKCU" : "HKLM", u8(key));
        out("uninstall_key_view=%s", wow64 && !o.currentuser ? "wow6432node" : "native");
        dat_add(dat, &datlen, sizeof dat, "root=%s\nkey=%s\n", o.currentuser ? "HKCU" : "HKLM", u8(key));
    }
    join(path, dir, L"unins000.dat");
    if (!write_file(path, dat, datlen))
        fail(4, "cannot write %s", u8(path));

    if (o.launch) {
        STARTUPINFOW si;
        PROCESS_INFORMATION pi;
        WCHAR cmd[PATH_CHARS * 2];
        memset(&si, 0, sizeof si);
        si.cb = sizeof si;
        /* The game shares the installer's output, so its lines land in the same log; its keys
         * carry `game_` (fakegame --key-prefix), so app=, pid=, cmdline=, window= and the sysinfo
         * lines keep one value each in that log. */
        si.dwFlags = STARTF_USESTDHANDLES;
        si.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
        si.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
        si.hStdError = GetStdHandle(STD_ERROR_HANDLE);
        SetHandleInformation(si.hStdInput, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        SetHandleInformation(si.hStdOutput, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        SetHandleInformation(si.hStdError, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        _snwprintf(cmd, PATH_CHARS * 2, L"\"%ls\" --from launch --seconds 20 --key-prefix game_", exe);
        cmd[PATH_CHARS * 2 - 1] = 0;
        if (!CreateProcessW(exe, cmd, NULL, NULL, TRUE, 0, NULL, exedir, &si, &pi))
            fail(4, "cannot launch %s (error %lu)", u8(exe), (unsigned long)GetLastError());
        out("launched_pid=%lu", (unsigned long)pi.dwProcessId);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }

    if (g_window) {
        ULONGLONG until = GetTickCount64() + 800;
        while (GetTickCount64() < until) {
            pump();
            Sleep(20);
        }
        DestroyWindow(g_window);
    }
    free(image);
    out("PASS fakesetup");
    if (g_log)
        fclose(g_log);
    return 0;
}
