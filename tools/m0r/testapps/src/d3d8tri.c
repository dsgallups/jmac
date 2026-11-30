/* d3d8tri.exe / d3d8tri32.exe: animated triangle through Direct3D 8.
 *   default        fixed-function T&L: untransformed XYZ|DIFFUSE vertices in a
 *                  vertex buffer, rotation set as the WORLD transform
 *   --rhw          fixed-function, pre-transformed XYZRHW vertices (DrawPrimitiveUP)
 *   --vs           vertex shader vs.1.1 (D3D8 declaration, hand-assembled, no d3dx8)
 *                  instead of fixed-function T&L
 *   --ps           pixel shader ps.1.1 instead of the fixed-function texture stages
 *                  (combines with any vertex path; --vs --ps is fully programmable)
 *   --no-readback  skip the back-buffer pixel check
 *
 * d3d8.dll is loaded at run time (there is no x86_64 import library, and a
 * missing DLL becomes a FAIL reason instead of a loader error). By default the
 * back buffer is lockable and frames 0 and N-1 are read back before Present:
 * the centre pixel must be the triangle's interpolated colour (~0x555555, the
 * centroid of red/green/blue) and the corner pixel the clear colour. That proves
 * the triangle was really rasterised, not only that the calls returned S_OK.
 *
 * Output contract: see common.h (key=value lines, then `PASS d3d8` or
 * `FAIL d3d8 <reason>`).
 */
#define COBJMACROS
#include "common.h"
#include <d3d8.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

typedef IDirect3D8 *(WINAPI *Direct3DCreate8_fn)(UINT);

static int g_rhw, g_vs_path, g_ps_path, g_no_readback;
static IDirect3D8 *g_d3d;
static IDirect3DDevice8 *g_dev;
static IDirect3DVertexBuffer8 *g_vb;
static DWORD g_vs, g_ps;
static D3DPRESENT_PARAMETERS g_pp;
static int g_readbacks, g_readback_fail;

/* vs.1.1 (1.x instruction tokens carry no length field):
 *   m4x4 oPos, v0, c0
 *   mov  oD0, v1 */
static const DWORD vs_code[] = {
    0xfffe0101,
    0x00000014, 0xc00f0000, 0x90e40000, 0xa0e40000,
    0x00000001, 0xd00f0000, 0x90e40001,
    0x0000ffff,
};
/* Stream 0: v0 = float3 position, v1 = D3DCOLOR. */
static const DWORD vs_decl[] = {
    D3DVSD_STREAM(0),
    D3DVSD_REG(0, D3DVSDT_FLOAT3),
    D3DVSD_REG(1, D3DVSDT_D3DCOLOR),
    D3DVSD_END(),
};
/* ps.1.1:  mov r0, v0 */
static const DWORD ps_code[] = {
    0xffff0101,
    0x00000001, 0x800f0000, 0x90e40000,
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
    if (!strcmp(argv[*i], "--rhw")) { g_rhw = 1; return 1; }
    if (!strcmp(argv[*i], "--vs")) { g_vs_path = 1; return 1; }
    if (!strcmp(argv[*i], "--ps")) { g_ps_path = 1; return 1; }
    if (!strcmp(argv[*i], "--no-readback")) { g_no_readback = 1; return 1; }
    return 0;
}

static const char *path_name(void)
{
    static char buf[64];
    snprintf(buf, sizeof buf, "%s+%s", g_vs_path ? "vs_1_1" : g_rhw ? "ffp_rhw" : "ffp_tnl",
             g_ps_path ? "ps_1_1" : "ffp_pixel");
    return buf;
}

static void identity(D3DMATRIX *m)
{
    memset(m, 0, sizeof *m);
    m->_11 = m->_22 = m->_33 = m->_44 = 1.0f;
}

static void setup_states(void)
{
    D3DMATRIX m;
    IDirect3DDevice8_SetRenderState(g_dev, D3DRS_CULLMODE, D3DCULL_NONE);
    IDirect3DDevice8_SetRenderState(g_dev, D3DRS_LIGHTING, FALSE);
    IDirect3DDevice8_SetRenderState(g_dev, D3DRS_ZENABLE, D3DZB_FALSE);
    IDirect3DDevice8_SetPixelShader(g_dev, g_ps_path ? g_ps : 0);
    if (g_vs_path) {
        IDirect3DDevice8_SetVertexShader(g_dev, g_vs);
        IDirect3DDevice8_SetStreamSource(g_dev, 0, g_vb, sizeof(struct vtx_xyz));
    } else if (g_rhw) {
        IDirect3DDevice8_SetVertexShader(g_dev, FVF_RHW);
    } else {
        IDirect3DDevice8_SetVertexShader(g_dev, FVF_XYZ);
        IDirect3DDevice8_SetStreamSource(g_dev, 0, g_vb, sizeof(struct vtx_xyz));
        identity(&m);
        IDirect3DDevice8_SetTransform(g_dev, D3DTS_VIEW, &m);
        IDirect3DDevice8_SetTransform(g_dev, D3DTS_PROJECTION, &m);
    }
    /* Texture stage 0 passes the diffuse colour through. */
    IDirect3DDevice8_SetTextureStageState(g_dev, 0, D3DTSS_COLOROP, D3DTOP_SELECTARG1);
    IDirect3DDevice8_SetTextureStageState(g_dev, 0, D3DTSS_COLORARG1, D3DTA_DIFFUSE);
    IDirect3DDevice8_SetTextureStageState(g_dev, 0, D3DTSS_ALPHAOP, D3DTOP_SELECTARG1);
    IDirect3DDevice8_SetTextureStageState(g_dev, 0, D3DTSS_ALPHAARG1, D3DTA_DIFFUSE);
    IDirect3DDevice8_SetTextureStageState(g_dev, 1, D3DTSS_COLOROP, D3DTOP_DISABLE);
}

static void fail_cleanup(void)
{
    /* Releasing the device leaves exclusive fullscreen and restores the mode. */
    if (g_dev) { IDirect3DDevice8_Release(g_dev); g_dev = NULL; }
}

static int find_mode(UINT w, UINT h, D3DFORMAT fmt, UINT *refresh)
{
    UINT i, n = IDirect3D8_GetAdapterModeCount(g_d3d, D3DADAPTER_DEFAULT);
    int found = 0;
    *refresh = 0;
    for (i = 0; i < n; i++) {
        D3DDISPLAYMODE m;
        if (FAILED(IDirect3D8_EnumAdapterModes(g_d3d, D3DADAPTER_DEFAULT, i, &m))) continue;
        if (m.Width == w && m.Height == h && m.Format == fmt) {
            found = 1;
            if (m.RefreshRate > *refresh) *refresh = m.RefreshRate;
        }
    }
    return found;
}

/* Reads one pixel from a locked 32-bit surface as 0xRRGGBB. */
static DWORD pixel_at(const D3DLOCKED_RECT *lr, int x, int y)
{
    const BYTE *row = (const BYTE *)lr->pBits + (LONG_PTR)y * lr->Pitch;
    return *(const DWORD *)(row + 4 * x) & 0x00ffffff;
}

static int near_rgb(DWORD c, int r, int g, int b, int tol)
{
    int cr = (int)((c >> 16) & 0xff), cg = (int)((c >> 8) & 0xff), cb = (int)(c & 0xff);
    return abs(cr - r) <= tol && abs(cg - g) <= tol && abs(cb - b) <= tol;
}

/* Checks the back buffer of the frame just drawn (call before Present). */
static void readback(const char *tag, int w, int h, D3DCOLOR clear)
{
    IDirect3DSurface8 *bb = NULL;
    D3DSURFACE_DESC d;
    D3DLOCKED_RECT lr;
    HRESULT hr;
    DWORD center, corner;
    int ok;
    char key[64];

    hr = IDirect3DDevice8_GetBackBuffer(g_dev, 0, D3DBACKBUFFER_TYPE_MONO, &bb);
    if (FAILED(hr) || !bb) tri_fail("readback %s: GetBackBuffer failed hr=0x%08lx", tag, (unsigned long)hr);
    IDirect3DSurface8_GetDesc(bb, &d);
    if (d.Format != D3DFMT_X8R8G8B8 && d.Format != D3DFMT_A8R8G8B8) {
        IDirect3DSurface8_Release(bb);
        snprintf(key, sizeof key, "readback_%s", tag);
        tri_kv(key, "skipped format=%d", (int)d.Format);
        return;
    }
    hr = IDirect3DSurface8_LockRect(bb, &lr, NULL, D3DLOCK_READONLY);
    if (FAILED(hr)) {
        IDirect3DSurface8_Release(bb);
        tri_fail("readback %s: LockRect on the back buffer failed hr=0x%08lx (rerun with --no-readback to skip)",
                 tag, (unsigned long)hr);
    }
    center = pixel_at(&lr, w / 2, h / 2);
    corner = pixel_at(&lr, 2, 2);
    IDirect3DSurface8_UnlockRect(bb);
    IDirect3DSurface8_Release(bb);

    /* Centroid of a red/green/blue triangle = (85, 85, 85); the clear colour
     * is (20, 20, 40..65) and is ruled out by the tolerance. */
    ok = near_rgb(center, 85, 85, 85, 35) &&
         near_rgb(corner, (int)((clear >> 16) & 0xff), (int)((clear >> 8) & 0xff), (int)(clear & 0xff), 12);
    snprintf(key, sizeof key, "readback_%s", tag);
    tri_kv(key, "center=0x%06lx corner=0x%06lx expect_center~0x555555 expect_corner=0x%06lx %s",
           (unsigned long)center, (unsigned long)corner, (unsigned long)(clear & 0xffffff), ok ? "ok" : "MISMATCH");
    g_readbacks++;
    if (!ok) g_readback_fail++;
}

int main(int argc, char **argv)
{
    tri_opts o;
    HWND hwnd;
    HRESULT hr;
    HMODULE d3d8;
    Direct3DCreate8_fn create8;
    D3DADAPTER_IDENTIFIER8 id;
    D3DCAPS8 caps;
    D3DDISPLAYMODE cur;
    IDirect3DSurface8 *bb;
    D3DSURFACE_DESC bbd;
    DWORD behavior;
    UINT refresh = 0;
    int w, h, lost = 0, frame;
    char adapter[600], dllpath[MAX_PATH];

    tri_init(&o, "d3d8", argc, argv, extra_args, "[--rhw | --vs] [--ps] [--no-readback]");
    if (g_rhw && g_vs_path) {
        printf("FAIL d3d8 bad-args --rhw and --vs are exclusive\n");
        exit(2);
    }
    tri_kv("d3d8_path", "%s", path_name());

    d3d8 = LoadLibraryA("d3d8.dll");
    if (!d3d8) tri_fail("LoadLibrary(d3d8.dll) failed (err %lu)", GetLastError());
    if (GetModuleFileNameA(d3d8, dllpath, sizeof dllpath)) tri_kv("d3d8_dll", "%s", dllpath);
    /* Wine marks its builtin PE DLLs with "Wine builtin DLL" right after the DOS header. */
    tri_kv("d3d8_builtin", "%d", memcmp((const char *)d3d8 + 0x40, "Wine builtin DLL", 16) == 0);
    create8 = (Direct3DCreate8_fn)(void *)GetProcAddress(d3d8, "Direct3DCreate8");
    if (!create8) tri_fail("Direct3DCreate8 not exported by d3d8.dll");
    g_d3d = create8(D3D_SDK_VERSION);
    if (!g_d3d) tri_fail("Direct3DCreate8 returned NULL");

    memset(&id, 0, sizeof id);
    if (FAILED(IDirect3D8_GetAdapterIdentifier(g_d3d, D3DADAPTER_DEFAULT, D3DENUM_NO_WHQL_LEVEL, &id)))
        tri_fail("GetAdapterIdentifier failed");
    snprintf(adapter, sizeof adapter, "%s", id.Description);
    tri_kv("adapter_driver", "%s", id.Driver);
    tri_kv("adapter_vendor_id", "0x%04lx", id.VendorId);
    tri_kv("adapter_device_id", "0x%04lx", id.DeviceId);
    tri_kv("adapter_driver_version", "%u.%u.%u.%u",
           (unsigned)HIWORD(id.DriverVersion.HighPart), (unsigned)LOWORD(id.DriverVersion.HighPart),
           (unsigned)HIWORD(id.DriverVersion.LowPart), (unsigned)LOWORD(id.DriverVersion.LowPart));
    if (SUCCEEDED(IDirect3D8_GetDeviceCaps(g_d3d, D3DADAPTER_DEFAULT, D3DDEVTYPE_HAL, &caps))) {
        tri_kv("caps_vs", "%lu.%lu", D3DSHADER_VERSION_MAJOR(caps.VertexShaderVersion), D3DSHADER_VERSION_MINOR(caps.VertexShaderVersion));
        tri_kv("caps_ps", "%lu.%lu", D3DSHADER_VERSION_MAJOR(caps.PixelShaderVersion), D3DSHADER_VERSION_MINOR(caps.PixelShaderVersion));
        tri_kv("caps_hw_tnl", "%d", (caps.DevCaps & D3DDEVCAPS_HWTRANSFORMANDLIGHT) != 0);
    }
    if (FAILED(IDirect3D8_GetAdapterDisplayMode(g_d3d, D3DADAPTER_DEFAULT, &cur)))
        tri_fail("GetAdapterDisplayMode failed");
    tri_kv("adapter_mode", "%ux%u@%u fmt=%d", cur.Width, cur.Height, cur.RefreshRate, (int)cur.Format);

    if (o.fullscreen) {
        if (o.width <= 0 || o.height <= 0) { o.width = (int)cur.Width; o.height = (int)cur.Height; }
        if (!find_mode((UINT)o.width, (UINT)o.height, D3DFMT_X8R8G8B8, &refresh))
            tri_fail("display mode %dx%d X8R8G8B8 not offered by EnumAdapterModes", o.width, o.height);
    }

    hwnd = tri_create_window(&o, "wintomac d3d8tri");
    w = o.width;
    h = o.height;

    memset(&g_pp, 0, sizeof g_pp);
    g_pp.BackBufferWidth = (UINT)w;
    g_pp.BackBufferHeight = (UINT)h;
    /* D3D8 windowed mode needs the back buffer in the desktop format. */
    g_pp.BackBufferFormat = o.fullscreen ? D3DFMT_X8R8G8B8 : cur.Format;
    g_pp.BackBufferCount = 1;
    g_pp.SwapEffect = D3DSWAPEFFECT_DISCARD;
    g_pp.hDeviceWindow = hwnd;
    g_pp.Windowed = o.fullscreen ? FALSE : TRUE;
    g_pp.Flags = g_no_readback ? 0 : D3DPRESENTFLAG_LOCKABLE_BACKBUFFER;
    /* D3D8: both fullscreen fields must be 0 (DEFAULT) for a windowed device. */
    g_pp.FullScreen_RefreshRateInHz = o.fullscreen ? refresh : 0;
    g_pp.FullScreen_PresentationInterval = !o.fullscreen ? D3DPRESENT_INTERVAL_DEFAULT
                                         : o.vsync ? D3DPRESENT_INTERVAL_ONE : D3DPRESENT_INTERVAL_IMMEDIATE;
    if (!o.fullscreen && !o.vsync) tri_kv("note", "D3D8 windowed devices have no present interval; --vsync 0 has no effect");

    behavior = D3DCREATE_HARDWARE_VERTEXPROCESSING;
    for (;;) {
        hr = IDirect3D8_CreateDevice(g_d3d, D3DADAPTER_DEFAULT, D3DDEVTYPE_HAL, hwnd, behavior, &g_pp, &g_dev);
        if (SUCCEEDED(hr)) break;
        if (behavior == D3DCREATE_HARDWARE_VERTEXPROCESSING) { behavior = D3DCREATE_SOFTWARE_VERTEXPROCESSING; continue; }
        tri_fail("CreateDevice failed hr=0x%08lx", (unsigned long)hr);
    }
    tri_on_fail(fail_cleanup);
    tri_kv("vertex_processing", "%s", behavior == D3DCREATE_HARDWARE_VERTEXPROCESSING ? "hardware" : "software");

    if (SUCCEEDED(IDirect3DDevice8_GetBackBuffer(g_dev, 0, D3DBACKBUFFER_TYPE_MONO, &bb))) {
        IDirect3DSurface8_GetDesc(bb, &bbd);
        w = (int)bbd.Width;
        h = (int)bbd.Height;
        tri_kv("backbuffer_format", "%d", (int)bbd.Format);
        IDirect3DSurface8_Release(bb);
    }
    if (SUCCEEDED(IDirect3DDevice8_GetDisplayMode(g_dev, &cur)))
        tri_kv("display_mode", "%ux%u@%u", cur.Width, cur.Height, cur.RefreshRate);

    if (g_ps_path) {
        hr = IDirect3DDevice8_CreatePixelShader(g_dev, ps_code, &g_ps);
        if (FAILED(hr)) tri_fail("CreatePixelShader failed hr=0x%08lx", (unsigned long)hr);
    }
    if (!g_rhw) {
        struct vtx_xyz *v;
        int i;
        if (g_vs_path) {
            hr = IDirect3DDevice8_CreateVertexShader(g_dev, vs_decl, vs_code, &g_vs, 0);
            if (FAILED(hr)) tri_fail("CreateVertexShader failed hr=0x%08lx", (unsigned long)hr);
        }
        hr = IDirect3DDevice8_CreateVertexBuffer(g_dev, 3 * sizeof(struct vtx_xyz), D3DUSAGE_WRITEONLY,
                                                 g_vs_path ? 0 : FVF_XYZ, D3DPOOL_MANAGED, &g_vb);
        if (FAILED(hr)) tri_fail("CreateVertexBuffer failed hr=0x%08lx", (unsigned long)hr);
        hr = IDirect3DVertexBuffer8_Lock(g_vb, 0, 0, (BYTE **)&v, 0);
        if (FAILED(hr)) tri_fail("VertexBuffer Lock failed hr=0x%08lx", (unsigned long)hr);
        for (i = 0; i < 3; i++) {
            v[i].x = tri_vertices[i].x;
            v[i].y = tri_vertices[i].y;
            v[i].z = 0.5f;
            v[i].c = vcolor(i);
        }
        IDirect3DVertexBuffer8_Unlock(g_vb);
    }
    setup_states();

    tri_loop_begin(&o);
    for (frame = 0; frame < o.frames && tri_pump(); frame++) {
        float rot[4];
        double t = tri_anim_time();
        D3DCOLOR clear = D3DCOLOR_XRGB(20, 20, (int)(40 + 25 * sin(t)));

        tri_rotation(rot, w, h);
        IDirect3DDevice8_Clear(g_dev, 0, NULL, D3DCLEAR_TARGET, clear, 1.0f, 0);
        IDirect3DDevice8_BeginScene(g_dev);
        if (g_vs_path) {
            /* Rows of the matrix are the dp4 rows of m4x4 (column vectors). */
            float m[16] = {
                rot[0] * rot[2], -rot[1] * rot[2], 0, 0,
                rot[1],           rot[0],          0, 0,
                0,                0,               1, 0,
                0,                0,               0, 1,
            };
            IDirect3DDevice8_SetVertexShaderConstant(g_dev, 0, m, 4);
            hr = IDirect3DDevice8_DrawPrimitive(g_dev, D3DPT_TRIANGLELIST, 0, 1);
        } else if (g_rhw) {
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
            hr = IDirect3DDevice8_DrawPrimitiveUP(g_dev, D3DPT_TRIANGLELIST, 1, v, sizeof v[0]);
        } else {
            /* Row-vector convention: v' = v * WORLD. */
            D3DMATRIX m;
            identity(&m);
            m._11 = rot[0] * rot[2]; m._12 = rot[1];
            m._21 = -rot[1] * rot[2]; m._22 = rot[0];
            IDirect3DDevice8_SetTransform(g_dev, D3DTS_WORLD, &m);
            hr = IDirect3DDevice8_DrawPrimitive(g_dev, D3DPT_TRIANGLELIST, 0, 1);
        }
        if (FAILED(hr) && frame == 0) tri_fail("DrawPrimitive failed hr=0x%08lx", (unsigned long)hr);
        IDirect3DDevice8_EndScene(g_dev);

        if (!g_no_readback && (frame == 0 || frame == o.frames - 1))
            readback(frame == 0 ? "first" : "last", w, h, clear);

        hr = IDirect3DDevice8_Present(g_dev, NULL, NULL, NULL, NULL);
        if (hr == D3DERR_DEVICELOST) {
            lost++;
            while (tri_pump()) {
                HRESULT c = IDirect3DDevice8_TestCooperativeLevel(g_dev);
                if (c == D3D_OK) break;
                if (c == D3DERR_DEVICENOTRESET) {
                    if (SUCCEEDED(IDirect3DDevice8_Reset(g_dev, &g_pp))) { setup_states(); break; }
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
    if (!g_no_readback) {
        tri_kv("readback_checks", "%d", g_readbacks);
        if (g_readback_fail) tri_fail("back-buffer readback mismatch in %d of %d checks (nothing drawn?)",
                                      g_readback_fail, g_readbacks);
    }

    tri_report(&o, adapter, w, h);

    if (g_vb) IDirect3DVertexBuffer8_Release(g_vb);
    if (g_vs) IDirect3DDevice8_DeleteVertexShader(g_dev, g_vs);
    if (g_ps) IDirect3DDevice8_DeletePixelShader(g_dev, g_ps);
    if (g_dev) IDirect3DDevice8_Release(g_dev);
    IDirect3D8_Release(g_d3d);
    DestroyWindow(hwnd);
    return 0;
}
