/* Shared helpers for the wintomac graphics test programs (*tri.exe).
 *
 * Every program prints `key=value` lines to stdout and ends with exactly one
 * verdict line: `PASS <api>` (exit 0) or `FAIL <api> <reason>` (exit 1).
 * Exit code 2 = bad command line, 3 = watchdog timeout.
 */
#ifndef WTM_COMMON_H
#define WTM_COMMON_H

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <stdio.h>
#include <stdint.h>

typedef struct tri_opts {
    int width, height;   /* requested back buffer size; 0 = default */
    int fullscreen;      /* --fullscreen: exclusive fullscreen / display mode change */
    int borderless;      /* --borderless: popup window covering the desktop */
    int frames;          /* --frames N (default 300) */
    int vsync;           /* --vsync 0|1 (default 1) */
    int timeout_s;       /* --timeout S, 0 disables the watchdog */
    int dpi_aware;       /* --dpiaware 0|1 (default 1) */
    /* Set by the program before tri_create_window(): when non-zero and
     * --fullscreen is given, common code switches the display mode itself
     * with ChangeDisplaySettings (OpenGL/Vulkan style). D3D9/DXGI leave it 0
     * and let the API do the mode switch. */
    int fs_change_display_mode;
} tri_opts;

/* Extra-argument hook: return 1 if argv[*i] (and possibly following values,
 * advancing *i) was consumed, 0 if unknown. */
typedef int (*tri_extra_arg_fn)(int argc, char **argv, int *i);

/* Parses the common flags, prints the environment header (program, os, wine
 * version) and arms the watchdog. Exits with code 2 on bad arguments. */
void tri_init(tri_opts *o, const char *api, int argc, char **argv,
              tri_extra_arg_fn extra, const char *extra_usage);

/* Returns the value for `--name value` or `--name=value` at argv[*i], or NULL.
 * Advances *i past a separate value. Exits with code 2 if the value is missing. */
const char *tri_arg_value(int argc, char **argv, int *i, const char *name);
int tri_parse_int(const char *s, int *out);

/* Creates and shows the test window. On return o->width/o->height hold the
 * client size actually obtained. */
HWND tri_create_window(tri_opts *o, const char *title);

/* Pumps pending window messages. Returns 0 once the user asked to quit
 * (close button or Escape). */
int tri_pump(void);
/* Returns 1 once after the window was resized (WM_SIZE). */
int tri_take_resized(void);
void tri_client_size(HWND hwnd, int *w, int *h);
/* Prints dpi=... for the window. */
void tri_print_dpi(HWND hwnd);

/* Registers a function that runs (once) before exiting on FAIL, e.g. to leave
 * exclusive fullscreen. */
void tri_on_fail(void (*fn)(void));

void tri_kv(const char *key, const char *fmt, ...) __attribute__((format(gnu_printf, 2, 3)));
void tri_fail(const char *fmt, ...) __attribute__((format(gnu_printf, 1, 2), noreturn));

/* UTF-16 -> UTF-8 into a small rotating static buffer. */
const char *tri_utf8(const WCHAR *w);

/* Frame timing. Call tri_loop_begin() right before the render loop and
 * tri_frame_done() right after each Present/SwapBuffers. */
void tri_loop_begin(const tri_opts *o);
void tri_frame_done(void);
int tri_frames_done(void);
double tri_anim_time(void);    /* seconds since tri_loop_begin() */
double tri_now_s(void);

/* Fills rot[4] = {cos(a), sin(a), aspect (h/w), t} for the shaders. */
void tri_rotation(float rot[4], int w, int h);

/* Prints the results block and `PASS <api>`. Call after the loop. */
void tri_report(const tri_opts *o, const char *adapter, int w, int h);

/* Restores the display mode if common code changed it. Safe to call twice. */
void tri_restore_display_mode(void);

/* The triangle used by every program: x, y, r, g, b. */
typedef struct tri_vertex { float x, y, r, g, b; } tri_vertex;
extern const tri_vertex tri_vertices[3];

#endif
