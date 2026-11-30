/* inputtest_core.h: the part of inputtest.c that needs no Windows: the counters, the event log,
 * the --mouse sums, the summary, and what ends a run (its time, the window closing, or a session
 * end). Plain C (stdarg, stdio and string only), so testapps/host/inputtest_core_test.c builds
 * this same code with the Mac's cc, and crates/wtm-testkit/tests/testapps_host.rs checks without
 * Wine what a run leaves on stdout when it ends. The includer defines now_s().
 */
#ifndef INPUTTEST_CORE_H
#define INPUTTEST_CORE_H

#include <stdarg.h>
#include <stdio.h>
#include <string.h>

static double now_s(void); /* seconds since the program started: the includer's clock */

/* ---- options & state ---------------------------------------------------- */
static int opt_quiet_mouse, opt_mouse;

/* --mouse: per-second sums (WP-1.7). */
static struct { int sec; long raw_dx, raw_dy, mv_dx, mv_dy; int raw_n, mv_n; } g_msec;
static struct { long long raw_dx, raw_dy, mv_dx, mv_dy; int seconds_with_motion; } g_mtot;
static int g_done; /* set once the summary starts: no more event lines */

#define LOG_LINES 32
static char g_lines[LOG_LINES][160];
static int g_line_next;
static int g_dirty;

static struct {
    int key_down, key_up, key_repeat, sys_key_down, sys_key_up, chars, dead_chars;
    int vk_seen[256];
    unsigned mods_seen; /* bit per modifier name index */
    int mouse_moves, btn_down[5], btn_up[5], dblclicks, wheel_v, wheel_h;
    int raw_mouse, raw_kbd, raw_hid, raw_dev_changes;
    long long raw_dx, raw_dy;
    int raw_mouse_btn, raw_mouse_wheel;
    int focus_gain, focus_loss;
    int xi_events, xi_presses, xi_pads_seen;
    int di_events, di_presses, di_devices;
    int queryendsession, endsession, sc_close, wm_close;
} S;

static const char *mod_names[] = { "LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "RAlt", "LWin", "RWin", "CapsLock", "NumLock" };

/* What the summary says about the controllers; inputtest.c's device code fills these in. */
#define MAX_DI 8
static const char *g_xinput_dll = "none";
static int g_ndi;                   /* DirectInput game controllers found */
static char g_di_name[MAX_DI][260]; /* their product names (MAX_PATH each) */

/* Prints the finished second's sums and starts the bucket for second `sec`. */
static void mouse_roll(int sec)
{
    if (!opt_mouse || g_done || sec == g_msec.sec) return;
    printf("mouse_second=%d raw_dx=%ld raw_dy=%ld raw_events=%d move_dx=%ld move_dy=%ld moves=%d\n",
           g_msec.sec, g_msec.raw_dx, g_msec.raw_dy, g_msec.raw_n, g_msec.mv_dx, g_msec.mv_dy, g_msec.mv_n);
    fflush(stdout);
    if (g_msec.raw_n || g_msec.mv_n) g_mtot.seconds_with_motion++;
    memset(&g_msec, 0, sizeof g_msec);
    g_msec.sec = sec;
}

/* mingw checks C99 formats (the Makefile's -D__USE_MINGW_ANSI_STDIO=1) only as gnu_printf; its
 * plain printf archetype is msvcrt's. The Mac's clang knows only printf. */
#ifdef __MINGW32__
#define LOGF_ARCHETYPE gnu_printf
#else
#define LOGF_ARCHETYPE printf
#endif
static void logf_(const char *src, const char *fmt, ...) __attribute__((format(LOGF_ARCHETYPE, 2, 3)));
static void logf_(const char *src, const char *fmt, ...)
{
    char body[512], line[600];
    size_t n;
    va_list ap;
    if (g_done) return;
    va_start(ap, fmt);
    vsnprintf(body, sizeof body, fmt, ap);
    va_end(ap);
    snprintf(line, sizeof line, "[%8.3f] %-6s %s", now_s(), src, body);
    printf("%s\n", line);
    fflush(stdout);
    n = strlen(line); /* the window shows the line's first 159 characters */
    if (n >= sizeof g_lines[0]) n = sizeof g_lines[0] - 1;
    memcpy(g_lines[g_line_next], line, n);
    g_lines[g_line_next][n] = 0;
    g_line_next = (g_line_next + 1) % LOG_LINES;
    g_dirty = 1;
}

/* ---- raw mouse batches --------------------------------------------------- */
static struct { double last; long dx, dy; int n; } g_rawm;

static void flush_raw_mouse(int force)
{
    double t = now_s();
    if (g_rawm.n && (force || t - g_rawm.last >= 0.1)) {
        if (!opt_quiet_mouse)
            logf_("raw", "mouse move dx=%ld dy=%ld (%d events)", g_rawm.dx, g_rawm.dy, g_rawm.n);
        g_rawm.dx = g_rawm.dy = 0;
        g_rawm.n = 0;
        g_rawm.last = t;
    }
}

/* ---- the end of a run ---------------------------------------------------- */
/* The summary and the verdict, then a flush: stdout is fully buffered (the UCRT takes _IOLBF for
 * _IOFBF), so whatever is not flushed is lost when the process is ended rather than exits. */
static void print_summary(void)
{
    int i, distinct = 0;
    char mods[160] = "";

    for (i = 0; i < 256; i++) distinct += S.vk_seen[i];
    for (i = 0; i < (int)(sizeof mod_names / sizeof mod_names[0]); i++)
        if (S.mods_seen & (1u << i)) { if (mods[0]) strcat(mods, ","); strcat(mods, mod_names[i]); }

    printf("summary_seconds=%.1f\n", now_s());
    printf("key_down=%d\nkey_up=%d\nkey_repeat=%d\nsys_key_down=%d\nsys_key_up=%d\n",
           S.key_down, S.key_up, S.key_repeat, S.sys_key_down, S.sys_key_up);
    printf("distinct_vkeys=%d\nchars=%d\ndead_chars=%d\nmodifiers_seen=%s\n", distinct, S.chars, S.dead_chars, mods[0] ? mods : "none");
    printf("mouse_moves=%d\n", S.mouse_moves);
    printf("mouse_buttons=left:%d right:%d middle:%d x1:%d x2:%d dblclick:%d\n",
           S.btn_down[0], S.btn_down[1], S.btn_down[2], S.btn_down[3], S.btn_down[4], S.dblclicks);
    printf("wheel_v=%d\nwheel_h=%d\n", S.wheel_v, S.wheel_h);
    printf("raw_mouse_events=%d\nraw_mouse_dx=%lld\nraw_mouse_dy=%lld\nraw_mouse_button_events=%d\nraw_mouse_wheel_events=%d\n",
           S.raw_mouse, S.raw_dx, S.raw_dy, S.raw_mouse_btn, S.raw_mouse_wheel);
    printf("raw_keyboard_events=%d\nraw_hid_events=%d\nraw_device_changes=%d\n", S.raw_kbd, S.raw_hid, S.raw_dev_changes);
    printf("xinput_dll=%s\nxinput_pads_seen=%d\nxinput_events=%d\nxinput_button_presses=%d\n",
           g_xinput_dll, S.xi_pads_seen, S.xi_events, S.xi_presses);
    printf("dinput_devices=%d\n", S.di_devices);
    for (i = 0; i < g_ndi; i++) printf("dinput_device=%d %s\n", i, g_di_name[i]);
    printf("dinput_events=%d\ndinput_button_presses=%d\n", S.di_events, S.di_presses);
    printf("focus_gained=%d\nfocus_lost=%d\n", S.focus_gain, S.focus_loss);
    printf("queryendsession=%d\nendsession=%d\nsc_close=%d\nwm_close=%d\n",
           S.queryendsession, S.endsession, S.sc_close, S.wm_close);
    if (opt_mouse)
        printf("mouse_dx_sum=%lld\nmouse_dy_sum=%lld\nmouse_move_dx_sum=%lld\nmouse_move_dy_sum=%lld\n"
               "mouse_seconds_with_motion=%d\n",
               S.raw_dx, S.raw_dy, g_mtot.mv_dx, g_mtot.mv_dy, g_mtot.seconds_with_motion);
    printf("PASS input\n");
    fflush(stdout);
}

/* Ends the logging: the last raw-mouse batch and (--mouse) the last, partial second, the reason,
 * then the summary. Once per run: whatever asks again prints nothing, so the verdict stays the
 * one last line. */
static void finish_run(const char *why)
{
    if (g_done) return;
    flush_raw_mouse(1);
    if (opt_mouse) mouse_roll(g_msec.sec + 1);
    logf_("info", "%s", why);
    g_done = 1;
    print_summary();
}

/* ---- session end (WP-4.2 R9) --------------------------------------------- */
/* WM_QUERYENDSESSION: Wine's Dock Quit and a logout end the session, and the lparam carries
 * ENDSESSION_CLOSEAPP/_CRITICAL/_LOGOFF. The window answers TRUE, which lets the session end. */
static void on_queryendsession(unsigned long long lparam)
{
    S.queryendsession++;
    logf_("session", "queryendsession lparam=0x%08llx", lparam);
}

/* WM_ENDSESSION. With `end` the session does end: once every window has returned from this
 * message, Wine's mac driver ends the process with TerminateProcess (winemac.drv's dllmain.c:
 * docs/design/m4/research/4.2-quit.md, section 2, step 3), so main() never gets to its
 * summary and nothing flushes stdio: row 54's Dock Quit log ended at the line logged here. The
 * run therefore ends here, summary and verdict flushed before the message returns. inputtest
 * stays observational: it does not quit by itself, and a process that nothing ends runs on,
 * printing no more, until its time is up. Without `end` (a window refused the query) the session
 * goes on, and so does the logging. */
static void on_endsession(int end, unsigned long long lparam)
{
    S.endsession++;
    logf_("session", "endsession end=%d lparam=0x%08llx", end ? 1 : 0, lparam);
    if (end) finish_run("session is ending");
}

#endif /* INPUTTEST_CORE_H */
