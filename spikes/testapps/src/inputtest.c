/* inputtest.exe: logs keyboard, mouse, raw input, XInput and DirectInput 8
 * controller events for --seconds N (default 15), then prints a summary and
 * "PASS input". Every event line starts with "[  t.ttt] <source>".
 *   --seconds N     how long to run (default 15)
 *   --width W / --height H   window client size (default 900x600)
 *   --capture       FPS-style: hide and clip the cursor to the window
 *   --rumble        rumble an XInput pad briefly when A is pressed
 *   --quiet-mouse   do not log individual WM_MOUSEMOVE/raw mouse batches
 * The process is DPI aware; the window shows the most recent events.
 */
#define DIRECTINPUT_VERSION 0x0800
#define COBJMACROS
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <windowsx.h>
#include <dinput.h>
#include <xinput.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdarg.h>
#include "sysinfo.h"

#ifndef WM_INPUT_DEVICE_CHANGE
#define WM_INPUT_DEVICE_CHANGE 0x00FE
#endif
#ifndef RIDEV_DEVNOTIFY
#define RIDEV_DEVNOTIFY 0x00002000
#endif
#ifndef GIDC_ARRIVAL
#define GIDC_ARRIVAL 1
#define GIDC_REMOVAL 2
#endif

/* ---- options & state ---------------------------------------------------- */
static int opt_seconds = 15, opt_w = 900, opt_h = 600, opt_capture, opt_rumble, opt_quiet_mouse;
static LARGE_INTEGER g_freq, g_start;
static HWND g_hwnd;
static volatile int g_quit;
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
} S;

static const char *mod_names[] = { "LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "RAlt", "LWin", "RWin", "CapsLock", "NumLock" };
static const int mod_vks[] = { VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN, VK_CAPITAL, VK_NUMLOCK };

static double now_s(void)
{
    LARGE_INTEGER c;
    QueryPerformanceCounter(&c);
    return (double)(c.QuadPart - g_start.QuadPart) / (double)g_freq.QuadPart;
}

static void logf_(const char *src, const char *fmt, ...) __attribute__((format(gnu_printf, 2, 3)));
static void logf_(const char *src, const char *fmt, ...)
{
    char body[512], line[600];
    va_list ap;
    if (g_done) return;
    va_start(ap, fmt);
    vsnprintf(body, sizeof body, fmt, ap);
    va_end(ap);
    snprintf(line, sizeof line, "[%8.3f] %-6s %s", now_s(), src, body);
    printf("%s\n", line);
    fflush(stdout);
    lstrcpynA(g_lines[g_line_next], line, sizeof g_lines[0]);
    g_line_next = (g_line_next + 1) % LOG_LINES;
    g_dirty = 1;
}

static const char *mods_string(void)
{
    static char buf[128];
    unsigned i;
    buf[0] = 0;
    for (i = 0; i < sizeof mod_vks / sizeof mod_vks[0]; i++) {
        SHORT st = GetKeyState(mod_vks[i]);
        int on = (mod_vks[i] == VK_CAPITAL || mod_vks[i] == VK_NUMLOCK) ? (st & 1) : (st & 0x8000) != 0;
        if (on) {
            if (buf[0]) strcat(buf, "+");
            strcat(buf, mod_names[i]);
            S.mods_seen |= 1u << i;
        }
    }
    return buf[0] ? buf : "none";
}

/* ---- raw input ----------------------------------------------------------- */
static struct { double last; long dx, dy; int n; } g_rawm;
static struct { HANDLE dev; double last; int n; } g_rawhid[8];

static const char *raw_type(DWORD t)
{
    return t == RIM_TYPEMOUSE ? "mouse" : t == RIM_TYPEKEYBOARD ? "keyboard" : "hid";
}

static void list_raw_devices(void)
{
    UINT n = 0, i;
    RAWINPUTDEVICELIST *list;
    if (GetRawInputDeviceList(NULL, &n, sizeof(RAWINPUTDEVICELIST)) != 0 || !n) {
        printf("raw_devices=0\n");
        return;
    }
    list = (RAWINPUTDEVICELIST *)calloc(n, sizeof *list);
    n = GetRawInputDeviceList(list, &n, sizeof(RAWINPUTDEVICELIST));
    if (n == (UINT)-1) n = 0;
    printf("raw_devices=%u\n", n);
    for (i = 0; i < n; i++) {
        char name[512] = "";
        UINT sz = sizeof name;
        RID_DEVICE_INFO info;
        UINT isz = sizeof info;
        memset(&info, 0, sizeof info);
        info.cbSize = sizeof info;
        GetRawInputDeviceInfoA(list[i].hDevice, RIDI_DEVICENAME, name, &sz);
        GetRawInputDeviceInfoA(list[i].hDevice, RIDI_DEVICEINFO, &info, &isz);
        if (list[i].dwType == RIM_TYPEHID)
            printf("raw_device=%u hid vid=0x%04lx pid=0x%04lx usage_page=0x%02x usage=0x%02x name=%s\n", i,
                   info.hid.dwVendorId, info.hid.dwProductId, info.hid.usUsagePage, info.hid.usUsage, name);
        else
            printf("raw_device=%u %s name=%s\n", i, raw_type(list[i].dwType), name);
    }
    free(list);
    fflush(stdout);
}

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

static void handle_raw_input(HRAWINPUT h)
{
    UINT sz = 0;
    static BYTE buf[4096];
    RAWINPUT *ri = (RAWINPUT *)buf;
    if (GetRawInputData(h, RID_INPUT, NULL, &sz, sizeof(RAWINPUTHEADER)) != 0 || sz > sizeof buf) return;
    if (GetRawInputData(h, RID_INPUT, buf, &sz, sizeof(RAWINPUTHEADER)) == (UINT)-1) return;

    if (ri->header.dwType == RIM_TYPEMOUSE) {
        RAWMOUSE *m = &ri->data.mouse;
        S.raw_mouse++;
        if (m->usFlags & MOUSE_MOVE_ABSOLUTE) {
            logf_("raw", "mouse absolute x=%ld y=%ld flags=0x%x", m->lLastX, m->lLastY, m->usFlags);
        } else if (m->lLastX || m->lLastY) {
            g_rawm.dx += m->lLastX;
            g_rawm.dy += m->lLastY;
            g_rawm.n++;
            S.raw_dx += m->lLastX;
            S.raw_dy += m->lLastY;
        }
        if (m->usButtonFlags & ~(RI_MOUSE_WHEEL | 0x0800 /* RI_MOUSE_HWHEEL */)) {
            S.raw_mouse_btn++;
            logf_("raw", "mouse buttons flags=0x%04x", m->usButtonFlags);
        }
        if (m->usButtonFlags & (RI_MOUSE_WHEEL | 0x0800)) {
            S.raw_mouse_wheel++;
            logf_("raw", "mouse %s delta=%d", (m->usButtonFlags & RI_MOUSE_WHEEL) ? "wheel" : "hwheel", (SHORT)m->usButtonData);
        }
        flush_raw_mouse(0);
    } else if (ri->header.dwType == RIM_TYPEKEYBOARD) {
        RAWKEYBOARD *k = &ri->data.keyboard;
        S.raw_kbd++;
        logf_("raw", "key %s make=0x%02x vkey=0x%02x flags=%s%s%s msg=0x%04x",
              (k->Flags & RI_KEY_BREAK) ? "up  " : "down", k->MakeCode, k->VKey,
              (k->Flags & RI_KEY_E0) ? "E0" : "", (k->Flags & RI_KEY_E1) ? "E1" : "",
              (k->Flags & (RI_KEY_E0 | RI_KEY_E1)) ? "" : "-", k->Message);
    } else {
        int i, slot = -1;
        double t = now_s();
        S.raw_hid++;
        for (i = 0; i < 8; i++) {
            if (g_rawhid[i].dev == ri->header.hDevice) { slot = i; break; }
            if (!g_rawhid[i].dev && slot < 0) slot = i;
        }
        if (slot >= 0) {
            if (g_rawhid[slot].dev != ri->header.hDevice) {
                g_rawhid[slot].dev = ri->header.hDevice;
                g_rawhid[slot].last = -1;
                g_rawhid[slot].n = 0;
            }
            g_rawhid[slot].n++;
            if (t - g_rawhid[slot].last >= 0.5) {
                logf_("raw", "hid dev=%p report_size=%lu count=%lu (+%d reports since last line)",
                      (void *)ri->header.hDevice, ri->data.hid.dwSizeHid, ri->data.hid.dwCount, g_rawhid[slot].n);
                g_rawhid[slot].n = 0;
                g_rawhid[slot].last = t;
            }
        }
    }
}

/* ---- XInput -------------------------------------------------------------- */
typedef DWORD (WINAPI *XInputGetState_fn)(DWORD, XINPUT_STATE *);
typedef DWORD (WINAPI *XInputGetCapabilities_fn)(DWORD, DWORD, XINPUT_CAPABILITIES *);
typedef DWORD (WINAPI *XInputSetState_fn)(DWORD, XINPUT_VIBRATION *);
static XInputGetState_fn pXInputGetState;
static XInputGetCapabilities_fn pXInputGetCapabilities;
static XInputSetState_fn pXInputSetState;
static const char *g_xinput_dll = "none";
static struct { int connected, ever; WORD buttons; XINPUT_GAMEPAD analog; double last_analog; double rumble_until; } g_pads[4];

static void load_xinput(void)
{
    static const char *names[] = { "xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll" };
    unsigned i;
    for (i = 0; i < 3; i++) {
        HMODULE m = LoadLibraryA(names[i]);
        if (!m) continue;
        pXInputGetState = (XInputGetState_fn)(void *)GetProcAddress(m, "XInputGetState");
        pXInputGetCapabilities = (XInputGetCapabilities_fn)(void *)GetProcAddress(m, "XInputGetCapabilities");
        pXInputSetState = (XInputSetState_fn)(void *)GetProcAddress(m, "XInputSetState");
        if (pXInputGetState) { g_xinput_dll = names[i]; break; }
    }
    printf("xinput_dll=%s\n", g_xinput_dll);
}

static const struct { WORD bit; const char *name; } xi_buttons[] = {
    { XINPUT_GAMEPAD_DPAD_UP, "DPadUp" }, { XINPUT_GAMEPAD_DPAD_DOWN, "DPadDown" },
    { XINPUT_GAMEPAD_DPAD_LEFT, "DPadLeft" }, { XINPUT_GAMEPAD_DPAD_RIGHT, "DPadRight" },
    { XINPUT_GAMEPAD_START, "Start" }, { XINPUT_GAMEPAD_BACK, "Back" },
    { XINPUT_GAMEPAD_LEFT_THUMB, "LThumb" }, { XINPUT_GAMEPAD_RIGHT_THUMB, "RThumb" },
    { XINPUT_GAMEPAD_LEFT_SHOULDER, "LB" }, { XINPUT_GAMEPAD_RIGHT_SHOULDER, "RB" },
    { XINPUT_GAMEPAD_A, "A" }, { XINPUT_GAMEPAD_B, "B" }, { XINPUT_GAMEPAD_X, "X" }, { XINPUT_GAMEPAD_Y, "Y" },
};

static int analog_changed(const XINPUT_GAMEPAD *a, const XINPUT_GAMEPAD *b)
{
    return abs(a->sThumbLX - b->sThumbLX) > 3000 || abs(a->sThumbLY - b->sThumbLY) > 3000 ||
           abs(a->sThumbRX - b->sThumbRX) > 3000 || abs(a->sThumbRY - b->sThumbRY) > 3000 ||
           abs(a->bLeftTrigger - b->bLeftTrigger) > 20 || abs(a->bRightTrigger - b->bRightTrigger) > 20;
}

static void poll_xinput(void)
{
    DWORD i;
    double t = now_s();
    if (!pXInputGetState) return;
    for (i = 0; i < 4; i++) {
        XINPUT_STATE st;
        DWORD r;
        memset(&st, 0, sizeof st);
        r = pXInputGetState(i, &st);
        if (r != ERROR_SUCCESS) {
            if (g_pads[i].connected) { logf_("xinput", "pad %lu disconnected", i); S.xi_events++; }
            g_pads[i].connected = 0;
            continue;
        }
        if (!g_pads[i].connected) {
            XINPUT_CAPABILITIES caps;
            memset(&caps, 0, sizeof caps);
            g_pads[i].connected = 1;
            if (!g_pads[i].ever) { g_pads[i].ever = 1; S.xi_pads_seen++; }
            if (pXInputGetCapabilities && pXInputGetCapabilities(i, 0, &caps) == ERROR_SUCCESS)
                logf_("xinput", "pad %lu connected type=%u subtype=%u flags=0x%x vibration=%u/%u", i, caps.Type,
                      caps.SubType, caps.Flags, caps.Vibration.wLeftMotorSpeed, caps.Vibration.wRightMotorSpeed);
            else
                logf_("xinput", "pad %lu connected", i);
            S.xi_events++;
            g_pads[i].buttons = st.Gamepad.wButtons;
            g_pads[i].analog = st.Gamepad;
            continue;
        }
        if (g_pads[i].rumble_until > 0 && t > g_pads[i].rumble_until && pXInputSetState) {
            XINPUT_VIBRATION v = { 0, 0 };
            pXInputSetState(i, &v);
            g_pads[i].rumble_until = 0;
        }
        {
            WORD changed = st.Gamepad.wButtons ^ g_pads[i].buttons;
            unsigned b;
            for (b = 0; b < sizeof xi_buttons / sizeof xi_buttons[0]; b++) {
                int down;
                if (!(changed & xi_buttons[b].bit)) continue;
                down = (st.Gamepad.wButtons & xi_buttons[b].bit) != 0;
                logf_("xinput", "pad %lu %s %s", i, xi_buttons[b].name, down ? "down" : "up");
                S.xi_events++;
                if (down) S.xi_presses++;
                if (down && opt_rumble && xi_buttons[b].bit == XINPUT_GAMEPAD_A && pXInputSetState) {
                    XINPUT_VIBRATION v = { 30000, 30000 };
                    pXInputSetState(i, &v);
                    g_pads[i].rumble_until = t + 0.3;
                }
            }
            g_pads[i].buttons = st.Gamepad.wButtons;
        }
        if (analog_changed(&st.Gamepad, &g_pads[i].analog) && t - g_pads[i].last_analog >= 0.05) {
            logf_("xinput", "pad %lu LX=%d LY=%d RX=%d RY=%d LT=%u RT=%u", i, st.Gamepad.sThumbLX, st.Gamepad.sThumbLY,
                  st.Gamepad.sThumbRX, st.Gamepad.sThumbRY, st.Gamepad.bLeftTrigger, st.Gamepad.bRightTrigger);
            S.xi_events++;
            g_pads[i].analog = st.Gamepad;
            g_pads[i].last_analog = t;
        }
    }
}

/* ---- DirectInput 8 ------------------------------------------------------- */
#define MAX_DI 8
static IDirectInput8A *g_di;
static struct { GUID guid; IDirectInputDevice8A *dev; DIJOYSTATE2 st; char name[MAX_PATH]; double last_analog; } g_didev[MAX_DI];
static int g_ndi;
static double g_di_last_scan = -10;

static BOOL CALLBACK di_enum_cb(LPCDIDEVICEINSTANCEA inst, LPVOID ctx)
{
    int i;
    IDirectInputDevice8A *d = NULL;
    DIPROPRANGE range;
    HRESULT hr;
    (void)ctx;
    for (i = 0; i < g_ndi; i++)
        if (IsEqualGUID(&g_didev[i].guid, &inst->guidInstance)) return DIENUM_CONTINUE;
    if (g_ndi >= MAX_DI) return DIENUM_STOP;
    hr = IDirectInput8_CreateDevice(g_di, &inst->guidInstance, &d, NULL);
    if (FAILED(hr)) { logf_("dinput", "CreateDevice(%s) failed hr=0x%08lx", inst->tszProductName, (unsigned long)hr); return DIENUM_CONTINUE; }
    IDirectInputDevice8_SetDataFormat(d, &c_dfDIJoystick2);
    IDirectInputDevice8_SetCooperativeLevel(d, g_hwnd, DISCL_BACKGROUND | DISCL_NONEXCLUSIVE);
    memset(&range, 0, sizeof range);
    range.diph.dwSize = sizeof range;
    range.diph.dwHeaderSize = sizeof range.diph;
    range.diph.dwHow = DIPH_DEVICE;
    range.lMin = -32768;
    range.lMax = 32767;
    IDirectInputDevice8_SetProperty(d, DIPROP_RANGE, &range.diph);
    hr = IDirectInputDevice8_Acquire(d);
    g_didev[g_ndi].guid = inst->guidInstance;
    g_didev[g_ndi].dev = d;
    lstrcpynA(g_didev[g_ndi].name, inst->tszProductName, MAX_PATH);
    memset(&g_didev[g_ndi].st, 0, sizeof g_didev[g_ndi].st);
    IDirectInputDevice8_Poll(d);
    IDirectInputDevice8_GetDeviceState(d, sizeof(DIJOYSTATE2), &g_didev[g_ndi].st);
    logf_("dinput", "device %d attached: \"%s\" type=0x%lx acquire=0x%08lx", g_ndi, inst->tszProductName,
          inst->dwDevType, (unsigned long)hr);
    g_ndi++;
    S.di_devices++;
    S.di_events++;
    return DIENUM_CONTINUE;
}

static void init_dinput(void)
{
    HRESULT hr = DirectInput8Create(GetModuleHandleA(NULL), DIRECTINPUT_VERSION, &IID_IDirectInput8A, (void **)&g_di, NULL);
    printf("dinput8=%s\n", SUCCEEDED(hr) ? "ok" : "failed");
    if (FAILED(hr)) { printf("dinput8_hr=0x%08lx\n", (unsigned long)hr); g_di = NULL; }
}

static void scan_dinput(void)
{
    if (!g_di) return;
    g_di_last_scan = now_s();
    IDirectInput8_EnumDevices(g_di, DI8DEVCLASS_GAMECTRL, di_enum_cb, NULL, DIEDFL_ATTACHEDONLY);
}

static void poll_dinput(void)
{
    int i, b;
    double t = now_s();
    if (!g_di) return;
    if (t - g_di_last_scan > 3.0) scan_dinput();
    for (i = 0; i < g_ndi; i++) {
        DIJOYSTATE2 st, *o = &g_didev[i].st;
        HRESULT hr;
        if (!g_didev[i].dev) continue;
        IDirectInputDevice8_Poll(g_didev[i].dev);
        hr = IDirectInputDevice8_GetDeviceState(g_didev[i].dev, sizeof st, &st);
        if (hr == DIERR_INPUTLOST || hr == DIERR_NOTACQUIRED) { IDirectInputDevice8_Acquire(g_didev[i].dev); continue; }
        if (FAILED(hr)) continue;
        for (b = 0; b < 128; b++) {
            if ((st.rgbButtons[b] & 0x80) != (o->rgbButtons[b] & 0x80)) {
                int down = (st.rgbButtons[b] & 0x80) != 0;
                logf_("dinput", "dev %d button %d %s", i, b, down ? "down" : "up");
                S.di_events++;
                if (down) S.di_presses++;
            }
        }
        for (b = 0; b < 4; b++) {
            if (st.rgdwPOV[b] != o->rgdwPOV[b]) {
                if (LOWORD(st.rgdwPOV[b]) == 0xFFFF) logf_("dinput", "dev %d pov %d centered", i, b);
                else logf_("dinput", "dev %d pov %d %lu.%02lu deg", i, b, st.rgdwPOV[b] / 100, st.rgdwPOV[b] % 100);
                S.di_events++;
            }
        }
        memcpy(o->rgbButtons, st.rgbButtons, sizeof st.rgbButtons);
        memcpy(o->rgdwPOV, st.rgdwPOV, sizeof st.rgdwPOV);
        if ((labs(st.lX - o->lX) > 3000 || labs(st.lY - o->lY) > 3000 || labs(st.lZ - o->lZ) > 3000 ||
             labs(st.lRx - o->lRx) > 3000 || labs(st.lRy - o->lRy) > 3000 || labs(st.lRz - o->lRz) > 3000 ||
             labs(st.rglSlider[0] - o->rglSlider[0]) > 3000 || labs(st.rglSlider[1] - o->rglSlider[1]) > 3000) &&
            t - g_didev[i].last_analog >= 0.05) {
            logf_("dinput", "dev %d X=%ld Y=%ld Z=%ld Rx=%ld Ry=%ld Rz=%ld S0=%ld S1=%ld", i, st.lX, st.lY, st.lZ,
                  st.lRx, st.lRy, st.lRz, st.rglSlider[0], st.rglSlider[1]);
            S.di_events++;
            g_didev[i].last_analog = t;
            *o = st;
        }
    }
}

/* ---- window ------------------------------------------------------------- */
static void apply_capture(int on)
{
    if (!opt_capture) return;
    if (on) {
        RECT r;
        POINT tl, br;
        GetClientRect(g_hwnd, &r);
        tl.x = r.left; tl.y = r.top; br.x = r.right; br.y = r.bottom;
        ClientToScreen(g_hwnd, &tl);
        ClientToScreen(g_hwnd, &br);
        r.left = tl.x; r.top = tl.y; r.right = br.x; r.bottom = br.y;
        ClipCursor(&r);
        while (ShowCursor(FALSE) >= 0) {}
    } else {
        ClipCursor(NULL);
        while (ShowCursor(TRUE) < 0) {}
    }
}

static const char *btn_name(int i) { static const char *n[] = { "left", "right", "middle", "x1", "x2" }; return n[i]; }

static void mouse_button(int b, int down, LPARAM l, int dbl)
{
    if (dbl) S.dblclicks++;
    else if (down) S.btn_down[b]++;
    else S.btn_up[b]++;
    logf_("mouse", "%s %s at %d,%d mods=%s", btn_name(b), dbl ? "dblclick" : down ? "down" : "up",
          GET_X_LPARAM(l), GET_Y_LPARAM(l), mods_string());
}

static void key_event(UINT msg, WPARAM w, LPARAM l)
{
    char name[64] = "";
    int up = (msg == WM_KEYUP || msg == WM_SYSKEYUP);
    int sys = (msg == WM_SYSKEYDOWN || msg == WM_SYSKEYUP);
    int repeat = !up && (l & (1 << 30));
    GetKeyNameTextA((LONG)l, name, sizeof name);
    if (up) { if (sys) S.sys_key_up++; else S.key_up++; }
    else if (repeat) S.key_repeat++;
    else { if (sys) S.sys_key_down++; else S.key_down++; S.vk_seen[w & 0xff] = 1; }
    if (repeat && S.key_repeat % 10 != 1) return; /* log 1 in 10 autorepeats */
    logf_("key", "%s%s vk=0x%02x name=\"%s\" scan=0x%02x ext=%d repeat=%d mods=%s",
          sys ? "sys" : "", up ? "up" : repeat ? "repeat" : "down", (unsigned)w, name,
          (unsigned)((l >> 16) & 0xff), (int)((l >> 24) & 1), repeat, mods_string());
}

static LRESULT CALLBACK wndproc(HWND h, UINT m, WPARAM w, LPARAM l)
{
    static double last_move;
    static int moves_since;
    switch (m) {
    case WM_CLOSE: g_quit = 1; return 0;
    case WM_KEYDOWN: case WM_KEYUP: case WM_SYSKEYDOWN: case WM_SYSKEYUP:
        key_event(m, w, l);
        return 0; /* swallow so Alt/F10 do not open the system menu */
    case WM_CHAR: case WM_SYSCHAR: case WM_DEADCHAR: case WM_SYSDEADCHAR: {
        WCHAR wc[2] = { (WCHAR)w, 0 };
        char u8[8] = "";
        if (m == WM_DEADCHAR || m == WM_SYSDEADCHAR) S.dead_chars++; else S.chars++;
        if (w >= 0x20) WideCharToMultiByte(CP_UTF8, 0, wc, 1, u8, sizeof u8 - 1, NULL, NULL);
        logf_("char", "%s U+%04X '%s'", m == WM_CHAR ? "char" : m == WM_SYSCHAR ? "syschar" : "deadchar", (unsigned)w, u8);
        return 0;
    }
    case WM_MOUSEMOVE: {
        double t = now_s();
        S.mouse_moves++;
        moves_since++;
        if (!opt_quiet_mouse && t - last_move >= 0.1) {
            logf_("mouse", "move to %d,%d (%d moves) mods=%s", GET_X_LPARAM(l), GET_Y_LPARAM(l), moves_since, mods_string());
            last_move = t;
            moves_since = 0;
        }
        return 0;
    }
    case WM_LBUTTONDOWN: mouse_button(0, 1, l, 0); return 0;
    case WM_LBUTTONUP: mouse_button(0, 0, l, 0); return 0;
    case WM_LBUTTONDBLCLK: mouse_button(0, 1, l, 1); return 0;
    case WM_RBUTTONDOWN: mouse_button(1, 1, l, 0); return 0;
    case WM_RBUTTONUP: mouse_button(1, 0, l, 0); return 0;
    case WM_RBUTTONDBLCLK: mouse_button(1, 1, l, 1); return 0;
    case WM_MBUTTONDOWN: mouse_button(2, 1, l, 0); return 0;
    case WM_MBUTTONUP: mouse_button(2, 0, l, 0); return 0;
    case WM_MBUTTONDBLCLK: mouse_button(2, 1, l, 1); return 0;
    case WM_XBUTTONDOWN: mouse_button(GET_XBUTTON_WPARAM(w) == XBUTTON1 ? 3 : 4, 1, l, 0); return TRUE;
    case WM_XBUTTONUP: mouse_button(GET_XBUTTON_WPARAM(w) == XBUTTON1 ? 3 : 4, 0, l, 0); return TRUE;
    case WM_XBUTTONDBLCLK: mouse_button(GET_XBUTTON_WPARAM(w) == XBUTTON1 ? 3 : 4, 1, l, 1); return TRUE;
    case WM_MOUSEWHEEL:
        S.wheel_v += GET_WHEEL_DELTA_WPARAM(w);
        logf_("mouse", "wheel delta=%d mods=%s", GET_WHEEL_DELTA_WPARAM(w), mods_string());
        return 0;
    case 0x020E: /* WM_MOUSEHWHEEL */
        S.wheel_h += GET_WHEEL_DELTA_WPARAM(w);
        logf_("mouse", "hwheel delta=%d", GET_WHEEL_DELTA_WPARAM(w));
        return 0;
    case WM_INPUT:
        handle_raw_input((HRAWINPUT)l);
        break; /* DefWindowProc must still see WM_INPUT */
    case WM_INPUT_DEVICE_CHANGE:
        S.raw_dev_changes++;
        logf_("raw", "device %s handle=%p", w == GIDC_ARRIVAL ? "arrival" : "removal", (void *)l);
        if (w == GIDC_ARRIVAL) g_di_last_scan = -10;
        return 0;
    case WM_SETFOCUS: S.focus_gain++; logf_("focus", "gained"); apply_capture(1); return 0;
    case WM_KILLFOCUS: S.focus_loss++; logf_("focus", "lost"); apply_capture(0); return 0;
    case WM_ACTIVATEAPP: logf_("focus", "activateapp %s", w ? "active" : "inactive"); break;
    case WM_ERASEBKGND: return 1;
    case WM_PAINT: {
        PAINTSTRUCT ps;
        HDC dc = BeginPaint(h, &ps);
        RECT r;
        HFONT f = (HFONT)GetStockObject(ANSI_FIXED_FONT), of;
        char hdr[200];
        int i, y = 4, lh;
        TEXTMETRICA tm;
        GetClientRect(h, &r);
        FillRect(dc, &r, (HBRUSH)GetStockObject(BLACK_BRUSH));
        of = (HFONT)SelectObject(dc, f);
        GetTextMetricsA(dc, &tm);
        lh = tm.tmHeight + 1;
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, RGB(255, 220, 80));
        snprintf(hdr, sizeof hdr, "wintomac inputtest: %.0f s left. Type, click, scroll, move the mouse, use a controller.",
                 (double)opt_seconds - now_s());
        TextOutA(dc, 6, y, hdr, (int)strlen(hdr));
        y += lh + 4;
        SetTextColor(dc, RGB(200, 255, 200));
        for (i = 0; i < LOG_LINES && y < r.bottom; i++) {
            const char *s = g_lines[(g_line_next + i) % LOG_LINES];
            if (*s) { TextOutA(dc, 6, y, s, (int)strlen(s)); y += lh; }
        }
        SelectObject(dc, of);
        EndPaint(h, &ps);
        return 0;
    }
    }
    return DefWindowProcW(h, m, w, l);
}

static int parse_args(int argc, char **argv)
{
    int i;
    for (i = 1; i < argc; i++) {
        const char *a = argv[i], *v = NULL;
        int *dst = NULL;
        if (!strcmp(a, "--capture")) { opt_capture = 1; continue; }
        if (!strcmp(a, "--rumble")) { opt_rumble = 1; continue; }
        if (!strcmp(a, "--quiet-mouse")) { opt_quiet_mouse = 1; continue; }
        if (!strcmp(a, "--help") || !strcmp(a, "-h")) {
            printf("usage: inputtest [--seconds N] [--width W] [--height H] [--capture] [--rumble] [--quiet-mouse]\n");
            exit(0);
        }
        if (!strncmp(a, "--seconds", 9)) dst = &opt_seconds;
        else if (!strncmp(a, "--width", 7)) dst = &opt_w;
        else if (!strncmp(a, "--height", 8)) dst = &opt_h;
        if (!dst) return 0;
        v = strchr(a, '=');
        if (v) v++;
        else if (i + 1 < argc) v = argv[++i];
        if (!v || atoi(v) <= 0) return 0;
        *dst = atoi(v);
    }
    return 1;
}

int main(int argc, char **argv)
{
    WNDCLASSW wc;
    RAWINPUTDEVICE rid[4];
    RECT r;
    DWORD style = WS_OVERLAPPEDWINDOW;
    HINSTANCE inst = GetModuleHandleA(NULL);
    double last_paint = 0, end;
    int i, distinct = 0;
    char mods[160] = "";

    setvbuf(stdout, NULL, _IOLBF, 4096);
    if (!parse_args(argc, argv)) {
        printf("FAIL input bad-args (see --help)\n");
        return 2;
    }
    QueryPerformanceFrequency(&g_freq);
    QueryPerformanceCounter(&g_start);
    printf("program=inputtest\npointer_size=%u\n", (unsigned)sizeof(void *));
    sysinfo_print();
    {
        typedef BOOL (WINAPI *SPDAC)(HANDLE);
        SPDAC f = (SPDAC)(void *)GetProcAddress(GetModuleHandleA("user32.dll"), "SetProcessDpiAwarenessContext");
        if (!f || !f((HANDLE)(INT_PTR)-4)) SetProcessDPIAware();
    }
    printf("seconds=%d\ncapture=%d\n", opt_seconds, opt_capture);
    printf("keyboard_layout=%08lx\n", (unsigned long)(ULONG_PTR)GetKeyboardLayout(0));

    memset(&wc, 0, sizeof wc);
    wc.style = CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = wndproc;
    wc.hInstance = inst;
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.lpszClassName = L"wintomac_inputtest";
    if (!RegisterClassW(&wc)) { printf("FAIL input RegisterClass (%lu)\n", GetLastError()); return 1; }
    r.left = 0; r.top = 0; r.right = opt_w; r.bottom = opt_h;
    AdjustWindowRect(&r, style, FALSE);
    g_hwnd = CreateWindowExW(0, wc.lpszClassName, L"wintomac inputtest", style, CW_USEDEFAULT, CW_USEDEFAULT,
                             r.right - r.left, r.bottom - r.top, NULL, NULL, inst, NULL);
    if (!g_hwnd) { printf("FAIL input CreateWindow (%lu)\n", GetLastError()); return 1; }
    ShowWindow(g_hwnd, SW_SHOW);
    SetForegroundWindow(g_hwnd);
    UpdateWindow(g_hwnd);

    list_raw_devices();
    rid[0].usUsagePage = 0x01; rid[0].usUsage = 0x02; /* mouse */
    rid[1].usUsagePage = 0x01; rid[1].usUsage = 0x06; /* keyboard */
    rid[2].usUsagePage = 0x01; rid[2].usUsage = 0x04; /* joystick */
    rid[3].usUsagePage = 0x01; rid[3].usUsage = 0x05; /* gamepad */
    for (i = 0; i < 4; i++) { rid[i].dwFlags = RIDEV_DEVNOTIFY; rid[i].hwndTarget = g_hwnd; }
    if (RegisterRawInputDevices(rid, 4, sizeof rid[0])) {
        printf("raw_input_registered=mouse,keyboard,joystick,gamepad\n");
    } else {
        printf("raw_input_registered=failed (%lu); retrying mouse+keyboard only\n", GetLastError());
        if (!RegisterRawInputDevices(rid, 2, sizeof rid[0])) printf("raw_input_registered=none (%lu)\n", GetLastError());
    }
    load_xinput();
    init_dinput();
    scan_dinput();
    printf("dinput_devices_at_start=%d\n", g_ndi);
    fflush(stdout);
    logf_("info", "logging for %d s", opt_seconds);

    end = (double)opt_seconds;
    while (!g_quit && now_s() < end) {
        MSG msg;
        MsgWaitForMultipleObjects(0, NULL, FALSE, 4, QS_ALLINPUT);
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT) g_quit = 1;
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        poll_xinput();
        poll_dinput();
        flush_raw_mouse(0);
        if (now_s() - last_paint > 0.1) {
            InvalidateRect(g_hwnd, NULL, FALSE);
            last_paint = now_s();
            g_dirty = 0;
        }
    }
    flush_raw_mouse(1);
    apply_capture(0);
    logf_("info", "%s", g_quit ? "window closed by user" : "time is up");
    g_done = 1;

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
    for (i = 0; i < g_ndi; i++) printf("dinput_device=%d %s\n", i, g_didev[i].name);
    printf("dinput_events=%d\ndinput_button_presses=%d\n", S.di_events, S.di_presses);
    printf("focus_gained=%d\nfocus_lost=%d\n", S.focus_gain, S.focus_loss);
    printf("PASS input\n");
    fflush(stdout);

    for (i = 0; i < g_ndi; i++) {
        IDirectInputDevice8_Unacquire(g_didev[i].dev);
        IDirectInputDevice8_Release(g_didev[i].dev);
    }
    if (g_di) IDirectInput8_Release(g_di);
    DestroyWindow(g_hwnd);
    return 0;
}
