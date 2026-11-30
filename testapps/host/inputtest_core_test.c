/* inputtest_core_test: runs inputtest's Windows-free half (src/inputtest_core.h) on the Mac, so
 * that what a run leaves on stdout when it ends can be checked without Wine. Built with the
 * Mac's cc and run by crates/wtm-testkit/tests/testapps_host.rs (`cargo nextest run -p
 * wtm-testkit --test testapps_host`); it is no Windows program and `make` does not build it.
 *
 *   inputtest_core_test dock-quit | outlives-session-end | cancelled-session-end | time-up
 *
 * Each scenario plays inputtest.c's part: it counts and logs the events as the window procedure
 * does and calls the core where inputtest.c calls it. Two things are as in the Windows program:
 * stdout is fully buffered (the UCRT takes inputtest's _IOLBF for _IOFBF, so only an fflush puts
 * a line in the log), and a process that Wine ends is gone at once: terminate_process() leaves
 * through _exit(), with no atexit handler and no flush of stdio.
 */
#include <stdlib.h>
#include <unistd.h>
#include "inputtest_core.h"

static double g_now;
static double now_s(void) { return g_now; }

/* TerminateProcess(GetCurrentProcess(), 0), as winemac.drv calls it after WM_ENDSESSION. */
static void terminate_process(void) { _exit(0); }

/* Row 54's run A: Dock > Quit on the tile. The session ends and Wine ends the process. */
static void dock_quit(void)
{
    g_xinput_dll = "xinput1_4.dll";
    g_now = 0.107; logf_("info", "logging for %d s", 350);
    g_now = 183.999; S.focus_gain++; logf_("focus", "gained");
    g_now = 184.011;
    on_queryendsession(0);
    on_endsession(1, 0);
    terminate_process();
}

/* --mouse, and a session end (a logout's lparam) that nothing follows: the loop runs on. */
static void outlives_session_end(void)
{
    opt_mouse = opt_quiet_mouse = 1;
    g_now = 0.100; logf_("info", "logging for %d s", 20);
    g_now = 1.200; mouse_roll((int)g_now);
    /* one raw motion and one WM_MOUSEMOVE in second 1, as inputtest.c adds them up */
    S.raw_mouse++; S.raw_dx += 5; S.raw_dy += -3;
    g_msec.raw_dx += 5; g_msec.raw_dy += -3; g_msec.raw_n++;
    g_rawm.dx += 5; g_rawm.dy += -3; g_rawm.n++;
    S.mouse_moves++;
    g_msec.mv_dx += 4; g_msec.mv_dy += -2; g_msec.mv_n++;
    g_mtot.mv_dx += 4; g_mtot.mv_dy += -2;
    g_now = 1.500;
    on_queryendsession(0x80000000ull);
    on_endsession(1, 0x80000000ull);
    /* The main loop's next rounds: a new second, an event, a second session end, the time. */
    g_now = 3.500; flush_raw_mouse(0); mouse_roll((int)g_now);
    S.focus_loss++; logf_("focus", "lost");
    on_queryendsession(0);
    on_endsession(1, 0);
    g_now = 20.000; finish_run("time is up");
}

/* A window refused the query: WM_ENDSESSION comes with FALSE and the run goes on. */
static void cancelled_session_end(void)
{
    g_now = 0.100; logf_("info", "logging for %d s", 15);
    g_now = 5.000;
    on_queryendsession(0);
    on_endsession(0, 0);
    g_now = 6.000; S.focus_loss++; logf_("focus", "lost");
    g_now = 15.000; finish_run("time is up");
}

/* The plain end, with every count set and a raw-mouse batch still pending. */
static void time_up(void)
{
    g_xinput_dll = "xinput1_4.dll";
    g_now = 0.731; logf_("info", "logging for %d s", 5);
    g_now = 0.802; S.focus_gain++; logf_("focus", "gained");
    S.key_down = 2; S.key_up = 2; S.key_repeat = 3; S.sys_key_down = 1; S.sys_key_up = 1;
    S.vk_seen[0x10] = S.vk_seen[0x41] = S.vk_seen[0x12] = 1;
    S.mods_seen = 1u << 0 | 1u << 4;
    S.chars = 1; S.dead_chars = 1;
    S.mouse_moves = 183; S.btn_down[0] = 4; S.btn_up[0] = 4; S.btn_down[3] = 1; S.dblclicks = 1;
    S.wheel_v = -240; S.wheel_h = 120;
    S.raw_mouse = 102; S.raw_dx = 567; S.raw_dy = -121; S.raw_mouse_btn = 6; S.raw_mouse_wheel = 2;
    S.raw_kbd = 6; S.raw_hid = 40; S.raw_dev_changes = 3;
    g_rawm.dx = 59; g_rawm.dy = -155; g_rawm.n = 10; g_rawm.last = 4.950;
    S.xi_pads_seen = 1; S.xi_events = 5; S.xi_presses = 2;
    g_ndi = 1; strcpy(g_di_name[0], "DualSense Wireless Controller");
    S.di_devices = 1; S.di_events = 4; S.di_presses = 1;
    g_now = 5.004; finish_run("time is up");
}

int main(int argc, char **argv)
{
    static const struct { const char *name; void (*run)(void); } scenarios[] = {
        { "dock-quit", dock_quit },
        { "outlives-session-end", outlives_session_end },
        { "cancelled-session-end", cancelled_session_end },
        { "time-up", time_up },
    };
    unsigned i;
    setvbuf(stdout, NULL, _IOFBF, 4096);
    for (i = 0; argc == 2 && i < sizeof scenarios / sizeof scenarios[0]; i++) {
        if (strcmp(argv[1], scenarios[i].name)) continue;
        scenarios[i].run();
        return 0; /* exit() flushes, as the Windows program's return from main() does */
    }
    fprintf(stderr, "usage: inputtest_core_test dock-quit|outlives-session-end|cancelled-session-end|time-up\n");
    return 2;
}
