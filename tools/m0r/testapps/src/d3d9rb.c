/* d3d9rb.exe / d3d9rb32.exe: spikes/testapps/src/d3d9tri.c plus the back-buffer
 * readback of d3d8tri.c (WP-0R.2). The spike's d3d9tri only checks that the calls
 * succeed; this copy also proves pixels: frames 0 and N-1 are read back before
 * Present (centre = interpolated triangle colour ~0x555555, corner = clear colour).
 * It exists to cross-check the D3D8 shader finding on the same wined3d path and
 * moves into testapps/ (as d3d9tri's readback) in WP-1.7.
 *
 * Original header:
 * d3d9tri.exe / d3d9tri32.exe: animated triangle through Direct3D 9.
 *   default        vs_2_0/ps_2_0 shaders (hand-assembled bytecode, no d3dx9)
 *   --ff           fixed-function pipeline (pre-transformed XYZRHW vertices)
 *   --ex           use Direct3D9Ex (Direct3DCreate9Ex / CreateDeviceEx / PresentEx)
 */
#define COBJMACROS
#include "common.h"
#include <d3d9.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

static int g_ff, g_ex;
static IDirect3D9 *g_d3d;
static IDirect3D9Ex *g_d3dex;
static IDirect3DDevice9 *g_dev;
static IDirect3DDevice9Ex *g_devex;
static IDirect3DVertexBuffer9 *g_vb;
static IDirect3DVertexShader9 *g_vs;
static IDirect3DPixelShader9 *g_ps;
static D3DPRESENT_PARAMETERS g_pp;
static int g_readbacks, g_readback_fail;

static int near_rgb(DWORD c, int r, int g, int b, int tol)
{
    int cr = (int)((c >> 16) & 0xff), cg = (int)((c >> 8) & 0xff), cb = (int)(c & 0xff);
    return abs(cr - r) <= tol && abs(cg - g) <= tol && abs(cb - b) <= tol;
}

/* Checks the back buffer of the frame just drawn (call before Present). */
static void readback(const char *tag, int w, int h, D3DCOLOR clear)
{
    IDirect3DSurface9 *bb = NULL;
    D3DLOCKED_RECT lr;
    HRESULT hr;
    DWORD center, corner;
    int ok;
    char key[64];

    hr = IDirect3DDevice9_GetBackBuffer(g_dev, 0, 0, D3DBACKBUFFER_TYPE_MONO, &bb);
    if (FAILED(hr) || !bb) tri_fail("readback %s: GetBackBuffer failed hr=0x%08lx", tag, (unsigned long)hr);
    hr = IDirect3DSurface9_LockRect(bb, &lr, NULL, D3DLOCK_READONLY);
    if (FAILED(hr)) {
        IDirect3DSurface9_Release(bb);
        tri_fail("readback %s: LockRect on the back buffer failed hr=0x%08lx", tag, (unsigned long)hr);
    }
    center = *(const DWORD *)((const BYTE *)lr.pBits + (LONG_PTR)(h / 2) * lr.Pitch + 4 * (w / 2)) & 0xffffff;
    corner = *(const DWORD *)((const BYTE *)lr.pBits + (LONG_PTR)2 * lr.Pitch + 4 * 2) & 0xffffff;
    IDirect3DSurface9_UnlockRect(bb);
    IDirect3DSurface9_Release(bb);
    ok = near_rgb(center, 85, 85, 85, 35) &&
         near_rgb(corner, (int)((clear >> 16) & 0xff), (int)((clear >> 8) & 0xff), (int)(clear & 0xff), 12);
    snprintf(key, sizeof key, "readback_%s", tag);
    tri_kv(key, "center=0x%06lx corner=0x%06lx expect_center~0x555555 expect_corner=0x%06lx %s",
           (unsigned long)center, (unsigned long)corner, (unsigned long)(clear & 0xffffff), ok ? "ok" : "MISMATCH");
    g_readbacks++;
    if (!ok) g_readback_fail++;
}

/* vs_2_0:  dcl_position v0; dcl_color v1; m4x4 oPos, v0, c0; mov oD0, v1 */
static const DWORD vs_code[] = {
    0xfffe0200,
    0x0200001f, 0x80000000, 0x900f0000,
    0x0200001f, 0x8000000a, 0x900f0001,
    0x03000014, 0xc00f0000, 0x90e40000, 0xa0e40000,
    0x02000001, 0xd00f0000, 0x90e40001,
    0x0000ffff,
};
/* ps_2_0:  dcl v0; mov oC0, v0 */
static const DWORD ps_code[] = {
    0xffff0200,
    0x0200001f, 0x80000000, 0x900f0000,
    0x02000001, 0x800f0800, 0x90e40000,
    0x0000ffff,
};

struct vtx_xyz { float x, y, z; D3DCOLOR c; };
struct vtx_rhw { float x, y, z, rhw; D3DCOLOR c; };
#define FVF_XYZ (D3DFVF_XYZ | D3DFVF_DIFFUSE)
#define FVF_RHW (D3DFVF_XYZRHW | D3DFVF_DIFFUSE)

static D3DCOLOR vcolor(int i)
{
    const tri_vertex *v = &tri_vertices[i];
    return D3DCOLOR_ARGB(255, (int)(v->r * 255), (int)(v->g * 255), (int)(v->b * 255));
}

static int extra_args(int argc, char **argv, int *i)
{
    (void)argc;
    if (!strcmp(argv[*i], "--ff")) { g_ff = 1; return 1; }
    if (!strcmp(argv[*i], "--ex")) { g_ex = 1; return 1; }
    return 0;
}

static void setup_states(void)
{
    IDirect3DDevice9_SetRenderState(g_dev, D3DRS_CULLMODE, D3DCULL_NONE);
    IDirect3DDevice9_SetRenderState(g_dev, D3DRS_LIGHTING, FALSE);
    IDirect3DDevice9_SetRenderState(g_dev, D3DRS_ZENABLE, D3DZB_FALSE);
    if (g_ff) {
        IDirect3DDevice9_SetVertexShader(g_dev, NULL);
        IDirect3DDevice9_SetPixelShader(g_dev, NULL);
        IDirect3DDevice9_SetFVF(g_dev, FVF_RHW);
    } else {
        IDirect3DDevice9_SetVertexShader(g_dev, g_vs);
        IDirect3DDevice9_SetPixelShader(g_dev, g_ps);
        IDirect3DDevice9_SetFVF(g_dev, FVF_XYZ);
        IDirect3DDevice9_SetStreamSource(g_dev, 0, g_vb, 0, sizeof(struct vtx_xyz));
    }
}

static void fail_cleanup(void)
{
    /* Releasing the device leaves exclusive fullscreen and restores the mode. */
    if (g_dev) { IDirect3DDevice9_Release(g_dev); g_dev = NULL; }
}

static int find_mode(UINT w, UINT h, UINT *refresh)
{
    UINT i, n = IDirect3D9_GetAdapterModeCount(g_d3d, D3DADAPTER_DEFAULT, D3DFMT_X8R8G8B8);
    int found = 0;
    *refresh = 0;
    for (i = 0; i < n; i++) {
        D3DDISPLAYMODE m;
        if (FAILED(IDirect3D9_EnumAdapterModes(g_d3d, D3DADAPTER_DEFAULT, D3DFMT_X8R8G8B8, i, &m))) continue;
        if (m.Width == w && m.Height == h) {
            found = 1;
            if (m.RefreshRate > *refresh) *refresh = m.RefreshRate;
        }
    }
    return found;
}

int main(int argc, char **argv)
{
    tri_opts o;
    HWND hwnd;
    HRESULT hr;
    D3DADAPTER_IDENTIFIER9 id;
    D3DCAPS9 caps;
    D3DDISPLAYMODEEX fsmode;
    D3DDISPLAYMODE cur;
    IDirect3DSurface9 *bb;
    D3DSURFACE_DESC bbd;
    DWORD behavior;
    UINT refresh = 0;
    int w, h, lost = 0, frame;
    char adapter[600];

    tri_init(&o, "d3d9", argc, argv, extra_args, "[--ff] [--ex]");
    tri_kv("program_variant", "d3d9tri+readback");
    tri_kv("d3d9_path", "%s", g_ff ? "fixed_function" : "shaders_vs2_ps2");
    tri_kv("d3d9ex", "%d", g_ex);

    if (g_ex) {
        typedef HRESULT (WINAPI *Direct3DCreate9Ex_fn)(UINT, IDirect3D9Ex **);
        HMODULE m = LoadLibraryA("d3d9.dll");
        Direct3DCreate9Ex_fn f = m ? (Direct3DCreate9Ex_fn)(void *)GetProcAddress(m, "Direct3DCreate9Ex") : NULL;
        if (!f) tri_fail("Direct3DCreate9Ex not exported by d3d9.dll");
        hr = f(D3D_SDK_VERSION, &g_d3dex);
        if (FAILED(hr) || !g_d3dex) tri_fail("Direct3DCreate9Ex failed hr=0x%08lx", (unsigned long)hr);
        g_d3d = (IDirect3D9 *)g_d3dex;
    } else {
        g_d3d = Direct3DCreate9(D3D_SDK_VERSION);
        if (!g_d3d) tri_fail("Direct3DCreate9 returned NULL");
    }

    memset(&id, 0, sizeof id);
    if (FAILED(IDirect3D9_GetAdapterIdentifier(g_d3d, D3DADAPTER_DEFAULT, 0, &id)))
        tri_fail("GetAdapterIdentifier failed");
    snprintf(adapter, sizeof adapter, "%s", id.Description);
    tri_kv("adapter_driver", "%s", id.Driver);
    tri_kv("adapter_vendor_id", "0x%04lx", id.VendorId);
    tri_kv("adapter_device_id", "0x%04lx", id.DeviceId);
    tri_kv("adapter_driver_version", "%u.%u.%u.%u",
           (unsigned)HIWORD(id.DriverVersion.HighPart), (unsigned)LOWORD(id.DriverVersion.HighPart),
           (unsigned)HIWORD(id.DriverVersion.LowPart), (unsigned)LOWORD(id.DriverVersion.LowPart));
    if (SUCCEEDED(IDirect3D9_GetDeviceCaps(g_d3d, D3DADAPTER_DEFAULT, D3DDEVTYPE_HAL, &caps))) {
        tri_kv("caps_vs", "%lu.%lu", D3DSHADER_VERSION_MAJOR(caps.VertexShaderVersion), D3DSHADER_VERSION_MINOR(caps.VertexShaderVersion));
        tri_kv("caps_ps", "%lu.%lu", D3DSHADER_VERSION_MAJOR(caps.PixelShaderVersion), D3DSHADER_VERSION_MINOR(caps.PixelShaderVersion));
    }
    IDirect3D9_GetAdapterDisplayMode(g_d3d, D3DADAPTER_DEFAULT, &cur);

    if (o.fullscreen) {
        if (o.width <= 0 || o.height <= 0) { o.width = (int)cur.Width; o.height = (int)cur.Height; }
        if (!find_mode((UINT)o.width, (UINT)o.height, &refresh))
            tri_fail("display mode %dx%d X8R8G8B8 not offered by EnumAdapterModes", o.width, o.height);
    }

    hwnd = tri_create_window(&o, "wintomac d3d9tri");
    w = o.width;
    h = o.height;

    memset(&g_pp, 0, sizeof g_pp);
    g_pp.BackBufferWidth = (UINT)w;
    g_pp.BackBufferHeight = (UINT)h;
    g_pp.BackBufferFormat = D3DFMT_X8R8G8B8;
    g_pp.BackBufferCount = 1;
    g_pp.SwapEffect = D3DSWAPEFFECT_DISCARD;
    g_pp.hDeviceWindow = hwnd;
    g_pp.Windowed = o.fullscreen ? FALSE : TRUE;
    g_pp.Flags = D3DPRESENTFLAG_LOCKABLE_BACKBUFFER;
    g_pp.FullScreen_RefreshRateInHz = o.fullscreen ? refresh : 0;
    g_pp.PresentationInterval = o.vsync ? D3DPRESENT_INTERVAL_ONE : D3DPRESENT_INTERVAL_IMMEDIATE;

    memset(&fsmode, 0, sizeof fsmode);
    fsmode.Size = sizeof fsmode;
    fsmode.Width = (UINT)w;
    fsmode.Height = (UINT)h;
    fsmode.RefreshRate = refresh;
    fsmode.Format = D3DFMT_X8R8G8B8;
    fsmode.ScanLineOrdering = D3DSCANLINEORDERING_PROGRESSIVE;

    behavior = D3DCREATE_HARDWARE_VERTEXPROCESSING;
    for (;;) {
        if (g_ex) {
            hr = IDirect3D9Ex_CreateDeviceEx(g_d3dex, D3DADAPTER_DEFAULT, D3DDEVTYPE_HAL, hwnd, behavior,
                                             &g_pp, o.fullscreen ? &fsmode : NULL, &g_devex);
            g_dev = (IDirect3DDevice9 *)g_devex;
        } else {
            hr = IDirect3D9_CreateDevice(g_d3d, D3DADAPTER_DEFAULT, D3DDEVTYPE_HAL, hwnd, behavior, &g_pp, &g_dev);
        }
        if (SUCCEEDED(hr)) break;
        if (behavior == D3DCREATE_HARDWARE_VERTEXPROCESSING) { behavior = D3DCREATE_SOFTWARE_VERTEXPROCESSING; continue; }
        tri_fail("CreateDevice%s failed hr=0x%08lx", g_ex ? "Ex" : "", (unsigned long)hr);
    }
    tri_on_fail(fail_cleanup);
    tri_kv("vertex_processing", "%s", behavior == D3DCREATE_HARDWARE_VERTEXPROCESSING ? "hardware" : "software");

    if (SUCCEEDED(IDirect3DDevice9_GetBackBuffer(g_dev, 0, 0, D3DBACKBUFFER_TYPE_MONO, &bb))) {
        IDirect3DSurface9_GetDesc(bb, &bbd);
        w = (int)bbd.Width;
        h = (int)bbd.Height;
        IDirect3DSurface9_Release(bb);
    }
    if (SUCCEEDED(IDirect3DDevice9_GetDisplayMode(g_dev, 0, &cur)))
        tri_kv("display_mode", "%ux%u@%u", cur.Width, cur.Height, cur.RefreshRate);

    if (!g_ff) {
        struct vtx_xyz *v;
        int i;
        hr = IDirect3DDevice9_CreateVertexShader(g_dev, vs_code, &g_vs);
        if (FAILED(hr)) tri_fail("CreateVertexShader failed hr=0x%08lx", (unsigned long)hr);
        hr = IDirect3DDevice9_CreatePixelShader(g_dev, ps_code, &g_ps);
        if (FAILED(hr)) tri_fail("CreatePixelShader failed hr=0x%08lx", (unsigned long)hr);
        hr = IDirect3DDevice9_CreateVertexBuffer(g_dev, 3 * sizeof(struct vtx_xyz), D3DUSAGE_WRITEONLY, FVF_XYZ,
                                                 g_ex ? D3DPOOL_DEFAULT : D3DPOOL_MANAGED, &g_vb, NULL);
        if (FAILED(hr)) tri_fail("CreateVertexBuffer failed hr=0x%08lx", (unsigned long)hr);
        hr = IDirect3DVertexBuffer9_Lock(g_vb, 0, 0, (void **)&v, 0);
        if (FAILED(hr)) tri_fail("VertexBuffer Lock failed hr=0x%08lx", (unsigned long)hr);
        for (i = 0; i < 3; i++) {
            v[i].x = tri_vertices[i].x;
            v[i].y = tri_vertices[i].y;
            v[i].z = 0.5f;
            v[i].c = vcolor(i);
        }
        IDirect3DVertexBuffer9_Unlock(g_vb);
    }
    setup_states();

    tri_loop_begin(&o);
    for (frame = 0; frame < o.frames && tri_pump(); frame++) {
        float rot[4];
        double t = tri_anim_time();
        D3DCOLOR clear = D3DCOLOR_XRGB(20, 20, (int)(40 + 25 * sin(t)));

        tri_rotation(rot, w, h);
        IDirect3DDevice9_Clear(g_dev, 0, NULL, D3DCLEAR_TARGET, clear, 1.0f, 0);
        IDirect3DDevice9_BeginScene(g_dev);
        if (!g_ff) {
            float m[16] = {
                rot[0] * rot[2], -rot[1] * rot[2], 0, 0,
                rot[1],           rot[0],          0, 0,
                0,                0,               1, 0,
                0,                0,               0, 1,
            };
            IDirect3DDevice9_SetVertexShaderConstantF(g_dev, 0, m, 4);
            hr = IDirect3DDevice9_DrawPrimitive(g_dev, D3DPT_TRIANGLELIST, 0, 1);
        } else {
            struct vtx_rhw v[3];
            int i;
            for (i = 0; i < 3; i++) {
                float x = tri_vertices[i].x, y = tri_vertices[i].y;
                float sx = (x * rot[0] - y * rot[1]) * rot[2];
                float sy = x * rot[1] + y * rot[0];
                v[i].x = (sx * 0.5f + 0.5f) * (float)w;
                v[i].y = (0.5f - sy * 0.5f) * (float)h;
                v[i].z = 0.5f;
                v[i].rhw = 1.0f;
                v[i].c = vcolor(i);
            }
            hr = IDirect3DDevice9_DrawPrimitiveUP(g_dev, D3DPT_TRIANGLELIST, 1, v, sizeof v[0]);
        }
        if (FAILED(hr) && frame == 0) tri_fail("DrawPrimitive failed hr=0x%08lx", (unsigned long)hr);
        IDirect3DDevice9_EndScene(g_dev);
        if (frame == 0 || frame == o.frames - 1) readback(frame == 0 ? "first" : "last", w, h, clear);

        if (g_ex) hr = IDirect3DDevice9Ex_PresentEx(g_devex, NULL, NULL, NULL, NULL, 0);
        else hr = IDirect3DDevice9_Present(g_dev, NULL, NULL, NULL, NULL);

        if (hr == D3DERR_DEVICELOST) {
            lost++;
            while (tri_pump()) {
                HRESULT c = IDirect3DDevice9_TestCooperativeLevel(g_dev);
                if (c == D3D_OK) break;
                if (c == D3DERR_DEVICENOTRESET) {
                    if (SUCCEEDED(IDirect3DDevice9_Reset(g_dev, &g_pp))) { setup_states(); break; }
                } else if (c != D3DERR_DEVICELOST) {
                    tri_fail("TestCooperativeLevel hr=0x%08lx", (unsigned long)c);
                }
                Sleep(20);
            }
        } else if (FAILED(hr)) {
            tri_fail("Present failed hr=0x%08lx", (unsigned long)hr);
        }
        tri_frame_done();
    }
    if (lost) tri_kv("device_lost_events", "%d", lost);
    tri_kv("readback_checks", "%d", g_readbacks);
    if (g_readback_fail) tri_fail("back-buffer readback mismatch in %d of %d checks (nothing drawn?)",
                                  g_readback_fail, g_readbacks);

    tri_report(&o, adapter, w, h);

    if (g_vb) IDirect3DVertexBuffer9_Release(g_vb);
    if (g_vs) IDirect3DVertexShader9_Release(g_vs);
    if (g_ps) IDirect3DPixelShader9_Release(g_ps);
    if (g_dev) IDirect3DDevice9_Release(g_dev);
    IDirect3D9_Release(g_d3d);
    DestroyWindow(hwnd);
    return 0;
}
