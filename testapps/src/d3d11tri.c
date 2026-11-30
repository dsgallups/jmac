/* d3d11tri.exe: animated triangle through Direct3D 11 + DXGI.
 * Creates the device with the highest available feature level (11_1 .. 9_1),
 * compiles HLSL at runtime with a profile that matches that level, and uses a
 * flip-model swap chain (falls back to the legacy blt model).
 *   --swap flip|blt   force the swap effect (default: flip, fall back to blt)
 *   --maxfl 9_3       cap the requested feature level (e.g. 9_1, 10_0, 11_0)
 *   --profile P       force the HLSL profile suffix for both shaders, e.g.
 *                     5_0, 4_0, 4_0_level_9_3 (default: derived from the level)
 *   --mode WxH[@Hz]   a display-mode request (WP-4.4a, for WP-4.2's experiments):
 *                     exclusive fullscreen at the output's closest mode
 *                     (FindClosestMatchingMode, ResizeTarget, SetFullscreenState);
 *                     prints the mode before, chosen, while fullscreen and after
 *                     leaving it (display_mode_restore=ok|MISMATCH, before PASS)
 *   --hdr[=hdr10|scrgb]  an HDR swap chain (WP-4.4a): R10G10B10A2 with the
 *                     ST.2084/BT.2020 colour space and HDR10 metadata (hdr10, the
 *                     default), or R16G16B16A16_FLOAT with linear scRGB; flip
 *                     model only, no blt fallback; FAILs naming the call a backend
 *                     refuses. The triangle's full-scale primaries are 10000-nit
 *                     values in hdr10, so EDR shows them far above SDR white
 * Frames 0 and N-1 copy the centre and corner pixels of the back buffer into a
 * staging texture before Present and check them (common.h "Back-buffer
 * readback").
 */
#define COBJMACROS
#include "common.h"
#include <d3d11.h>
#include <dxgi1_6.h>
#include <math.h>
#include <string.h>
#include "d3dshared.h"

static ID3D11Device *dev;
static ID3D11DeviceContext *ctx;
static IDXGISwapChain *sc;
static ID3D11RenderTargetView *rtv;
static UINT bbw, bbh;
static int g_fs_active;
static int g_swap_pref; /* 0 auto, 1 flip, 2 blt */
static D3D_FEATURE_LEVEL g_maxfl = D3D_FEATURE_LEVEL_11_1;
static const char *g_profile;
static int g_mode_w, g_mode_h, g_mode_hz; /* --mode; 0 = no request */
static int g_hdr;                         /* --hdr: 0 off, 1 hdr10, 2 scrgb */
static DXGI_FORMAT g_fmt = DXGI_FORMAT_R8G8B8A8_UNORM;

static const char *fmt_name(DXGI_FORMAT f)
{
    switch (f) {
    case DXGI_FORMAT_R8G8B8A8_UNORM: return "R8G8B8A8_UNORM";
    case DXGI_FORMAT_R10G10B10A2_UNORM: return "R10G10B10A2_UNORM";
    case DXGI_FORMAT_R16G16B16A16_FLOAT: return "R16G16B16A16_FLOAT";
    default: return "other";
    }
}

static float half_to_float(unsigned short h)
{
    unsigned e = (h >> 10) & 0x1f, m = h & 0x3ff;
    float v;
    if (e == 0) v = ldexpf((float)m, -24);
    else if (e == 31) v = m ? 0.0f : 65504.0f;
    else v = ldexpf((float)(m | 0x400), (int)e - 25);
    return (h & 0x8000) ? -v : v;
}

/* One back-buffer pixel in g_fmt as 0xRRGGBB (8 bits per channel, clamped). */
static unsigned pixel_rgb8(const BYTE *p)
{
    if (g_fmt == DXGI_FORMAT_R10G10B10A2_UNORM) {
        unsigned v = (unsigned)p[0] | (unsigned)p[1] << 8 | (unsigned)p[2] << 16 | (unsigned)p[3] << 24;
        return ((v & 0x3ff) >> 2) << 16 | (((v >> 10) & 0x3ff) >> 2) << 8 | ((v >> 20) & 0x3ff) >> 2;
    }
    if (g_fmt == DXGI_FORMAT_R16G16B16A16_FLOAT) {
        float c[3];
        int i;
        for (i = 0; i < 3; i++) c[i] = half_to_float((unsigned short)(p[2 * i] | p[2 * i + 1] << 8));
        return tri_rgb8(c[0], c[1], c[2]);
    }
    return ((unsigned)p[0] << 16) | ((unsigned)p[1] << 8) | p[2];
}

static int extra_args(int argc, char **argv, int *i)
{
    const char *v;
    if ((v = tri_arg_value(argc, argv, i, "--swap"))) {
        if (!strcmp(v, "flip")) g_swap_pref = 1;
        else if (!strcmp(v, "blt")) g_swap_pref = 2;
        else return 0;
        return 1;
    }
    if ((v = tri_arg_value(argc, argv, i, "--profile"))) { g_profile = v; return 1; }
    if ((v = tri_arg_value(argc, argv, i, "--mode"))) return tri_parse_mode(v, &g_mode_w, &g_mode_h, &g_mode_hz);
    if (!strcmp(argv[*i], "--hdr") || !strcmp(argv[*i], "--hdr=hdr10")) { g_hdr = 1; return 1; }
    if (!strcmp(argv[*i], "--hdr=scrgb")) { g_hdr = 2; return 1; }
    if ((v = tri_arg_value(argc, argv, i, "--maxfl"))) {
        static const struct { const char *n; D3D_FEATURE_LEVEL fl; } m[] = {
            { "9_1", D3D_FEATURE_LEVEL_9_1 }, { "9_2", D3D_FEATURE_LEVEL_9_2 }, { "9_3", D3D_FEATURE_LEVEL_9_3 },
            { "10_0", D3D_FEATURE_LEVEL_10_0 }, { "10_1", D3D_FEATURE_LEVEL_10_1 },
            { "11_0", D3D_FEATURE_LEVEL_11_0 }, { "11_1", D3D_FEATURE_LEVEL_11_1 },
        };
        unsigned k;
        for (k = 0; k < sizeof m / sizeof m[0]; k++)
            if (!strcmp(v, m[k].n)) { g_maxfl = m[k].fl; return 1; }
        return 0;
    }
    return 0;
}

static void fail_cleanup(void)
{
    if (sc && g_fs_active) IDXGISwapChain_SetFullscreenState(sc, FALSE, NULL);
}

static void create_rtv(void)
{
    ID3D11Texture2D *bb;
    D3D11_TEXTURE2D_DESC d;
    HRESULT hr = IDXGISwapChain_GetBuffer(sc, 0, &IID_ID3D11Texture2D, (void **)&bb);
    if (FAILED(hr)) tri_fail("GetBuffer failed hr=0x%08lx", (unsigned long)hr);
    hr = ID3D11Device_CreateRenderTargetView(dev, (ID3D11Resource *)bb, NULL, &rtv);
    if (FAILED(hr)) tri_fail("CreateRenderTargetView failed hr=0x%08lx", (unsigned long)hr);
    ID3D11Texture2D_GetDesc(bb, &d);
    bbw = d.Width;
    bbh = d.Height;
    ID3D11Texture2D_Release(bb);
}

static void resize_buffers(void)
{
    HRESULT hr;
    ID3D11DeviceContext_OMSetRenderTargets(ctx, 0, NULL, NULL);
    if (rtv) { ID3D11RenderTargetView_Release(rtv); rtv = NULL; }
    hr = IDXGISwapChain_ResizeBuffers(sc, 0, 0, 0, DXGI_FORMAT_UNKNOWN, 0);
    if (FAILED(hr)) tri_fail("ResizeBuffers failed hr=0x%08lx", (unsigned long)hr);
    create_rtv();
}

/* Copies the centre and a corner pixel of the current back buffer (g_fmt)
 * into a 2x1 staging texture and checks them against the frame's clear colour. */
static void readback(const char *tag, unsigned clear)
{
    static ID3D11Texture2D *staging;
    ID3D11Texture2D *bb = NULL;
    D3D11_TEXTURE2D_DESC td;
    D3D11_MAPPED_SUBRESOURCE ms;
    D3D11_BOX box;
    const BYTE *p;
    HRESULT hr;
    unsigned px[2];
    int i, bpp = g_fmt == DXGI_FORMAT_R16G16B16A16_FLOAT ? 8 : 4;

    if (!staging) {
        memset(&td, 0, sizeof td);
        td.Width = 2;
        td.Height = 1;
        td.MipLevels = 1;
        td.ArraySize = 1;
        td.Format = g_fmt;
        td.SampleDesc.Count = 1;
        td.Usage = D3D11_USAGE_STAGING;
        td.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        hr = ID3D11Device_CreateTexture2D(dev, &td, NULL, &staging);
        if (FAILED(hr)) tri_fail("readback %s: CreateTexture2D(staging) failed hr=0x%08lx", tag, (unsigned long)hr);
    }
    hr = IDXGISwapChain_GetBuffer(sc, 0, &IID_ID3D11Texture2D, (void **)&bb);
    if (FAILED(hr)) tri_fail("readback %s: GetBuffer failed hr=0x%08lx", tag, (unsigned long)hr);
    for (i = 0; i < 2; i++) {
        UINT x = i == 0 ? bbw / 2 : 2, y = i == 0 ? bbh / 2 : 2;
        box.left = x; box.right = x + 1; box.top = y; box.bottom = y + 1; box.front = 0; box.back = 1;
        ID3D11DeviceContext_CopySubresourceRegion(ctx, (ID3D11Resource *)staging, 0, (UINT)i, 0, 0,
                                                  (ID3D11Resource *)bb, 0, &box);
    }
    ID3D11Texture2D_Release(bb);
    hr = ID3D11DeviceContext_Map(ctx, (ID3D11Resource *)staging, 0, D3D11_MAP_READ, 0, &ms);
    if (FAILED(hr)) tri_fail("readback %s: Map(staging) failed hr=0x%08lx", tag, (unsigned long)hr);
    p = (const BYTE *)ms.pData;
    for (i = 0; i < 2; i++) px[i] = pixel_rgb8(p + bpp * i);
    ID3D11DeviceContext_Unmap(ctx, (ID3D11Resource *)staging, 0);
    tri_readback_check(tag, px[0], px[1], clear);
}

static void check_present(HRESULT hr)
{
    if (hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET)
        tri_fail("Present: device removed hr=0x%08lx reason=0x%08lx", (unsigned long)hr,
                 (unsigned long)ID3D11Device_GetDeviceRemovedReason(dev));
    if (FAILED(hr)) tri_fail("Present failed hr=0x%08lx", (unsigned long)hr);
}

/* --hdr: the swap chain's colour space (IDXGISwapChain3) and, for hdr10, HDR10 metadata
 * (IDXGISwapChain4). A backend without the interface or refusing the colour space FAILs; the
 * metadata is reported only. */
static void setup_hdr(void)
{
    IDXGISwapChain3 *sc3 = NULL;
    IDXGISwapChain4 *sc4 = NULL;
    DXGI_COLOR_SPACE_TYPE cs = g_hdr == 1 ? DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                                          : DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709;
    const char *cs_name = g_hdr == 1 ? "rgb_full_g2084_none_p2020" : "rgb_full_g10_none_p709";
    UINT support = 0;
    HRESULT hr;

    tri_kv("hdr_color_space", "%s", cs_name);
    hr = IDXGISwapChain_QueryInterface(sc, &IID_IDXGISwapChain3, (void **)&sc3);
    if (FAILED(hr) || !sc3) tri_fail("--hdr: no IDXGISwapChain3 (DXGI 1.4) hr=0x%08lx", (unsigned long)hr);
    hr = IDXGISwapChain3_CheckColorSpaceSupport(sc3, cs, &support);
    if (FAILED(hr)) tri_kv("hdr_color_space_support", "error hr=0x%08lx", (unsigned long)hr);
    else tri_kv("hdr_color_space_support", "0x%x present=%d", support,
                (support & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT) ? 1 : 0);
    hr = IDXGISwapChain3_SetColorSpace1(sc3, cs);
    if (FAILED(hr)) tri_fail("--hdr: SetColorSpace1(%s) failed hr=0x%08lx", cs_name, (unsigned long)hr);
    tri_kv("hdr_set_color_space", "ok");
    if (g_hdr == 1) {
        hr = IDXGISwapChain_QueryInterface(sc, &IID_IDXGISwapChain4, (void **)&sc4);
        if (SUCCEEDED(hr) && sc4) {
            /* BT.2020 primaries and D65 in 0.00002 units, a 1000-nit mastering display. */
            DXGI_HDR_METADATA_HDR10 md;
            memset(&md, 0, sizeof md);
            md.RedPrimary[0] = 35400; md.RedPrimary[1] = 14600;
            md.GreenPrimary[0] = 8500; md.GreenPrimary[1] = 39850;
            md.BluePrimary[0] = 6550; md.BluePrimary[1] = 2300;
            md.WhitePoint[0] = 15635; md.WhitePoint[1] = 16450;
            md.MaxMasteringLuminance = 1000;
            md.MinMasteringLuminance = 1;
            md.MaxContentLightLevel = 1000;
            md.MaxFrameAverageLightLevel = 400;
            hr = IDXGISwapChain4_SetHDRMetaData(sc4, DXGI_HDR_METADATA_TYPE_HDR10, sizeof md, &md);
            if (FAILED(hr)) tri_kv("hdr_metadata", "failed hr=0x%08lx", (unsigned long)hr);
            else tri_kv("hdr_metadata", "set");
            IDXGISwapChain4_Release(sc4);
        } else {
            tri_kv("hdr_metadata", "unsupported hr=0x%08lx", (unsigned long)hr);
        }
    }
    IDXGISwapChain3_Release(sc3);
}

/* --hdr: what the output says about itself (IDXGIOutput6::GetDesc1). */
static void print_output_hdr(IDXGIOutput *output)
{
    IDXGIOutput6 *o6 = NULL;
    DXGI_OUTPUT_DESC1 d;
    if (FAILED(IDXGIOutput_QueryInterface(output, &IID_IDXGIOutput6, (void **)&o6)) || !o6) {
        tri_kv("output_desc1", "unsupported");
        return;
    }
    if (SUCCEEDED(IDXGIOutput6_GetDesc1(o6, &d))) {
        tri_kv("output_color_space", "%d%s", (int)d.ColorSpace,
               d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 ? " (hdr10)"
               : d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709 ? " (srgb)" : "");
        tri_kv("output_bits_per_color", "%u", d.BitsPerColor);
        tri_kv("output_luminance", "min=%.4f max=%.1f max_full_frame=%.1f", d.MinLuminance, d.MaxLuminance,
               d.MaxFullFrameLuminance);
    } else {
        tri_kv("output_desc1", "failed");
    }
    IDXGIOutput6_Release(o6);
}

int main(int argc, char **argv)
{
    static const D3D_FEATURE_LEVEL all_levels[] = {
        D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0,
        D3D_FEATURE_LEVEL_9_3, D3D_FEATURE_LEVEL_9_2, D3D_FEATURE_LEVEL_9_1,
    };
    tri_opts o;
    HWND hwnd;
    HRESULT hr;
    D3D_FEATURE_LEVEL fl;
    const D3D_FEATURE_LEVEL *levels = all_levels;
    UINT nlevels = sizeof all_levels / sizeof all_levels[0];
    IDXGIDevice *dxgidev = NULL;
    IDXGIAdapter *adapter = NULL;
    IDXGIFactory *factory = NULL;
    IDXGIFactory2 *factory2 = NULL;
    IDXGIOutput *output = NULL;
    DXGI_ADAPTER_DESC ad;
    const char *swap_name = NULL, *vs_prof, *ps_prof;
    char vs_buf[32], ps_buf[32];
    tri_D3DCompile_fn compile;
    ID3DBlob *vsb, *psb;
    ID3D11VertexShader *vs;
    ID3D11PixelShader *ps;
    ID3D11InputLayout *il;
    ID3D11Buffer *vb, *cb;
    ID3D11RasterizerState *rs;
    D3D11_BUFFER_DESC bd;
    D3D11_SUBRESOURCE_DATA sd;
    D3D11_RASTERIZER_DESC rsd;
    UINT stride = sizeof(tri_vertex), offset = 0;
    char adapter_name[256];
    int frame, mode_w0 = 0, mode_h0 = 0, mode_hz0 = 0;
    static const D3D11_INPUT_ELEMENT_DESC elems[] = {
        { "POSITION", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0 },
        { "COLOR", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 8, D3D11_INPUT_PER_VERTEX_DATA, 0 },
    };

    tri_init(&o, "d3d11", argc, argv, extra_args, "[--swap flip|blt] [--maxfl 9_1|9_3|10_0|11_0|11_1] [--profile 5_0|4_0|4_0_level_9_3]\n"
             "          [--mode WxH[@Hz]] [--hdr[=hdr10|scrgb]]");
    while (nlevels > 1 && levels[0] > g_maxfl) { levels++; nlevels--; }
    if (g_mode_w) {
        if (o.borderless || o.offscreen) {
            printf("FAIL d3d11 bad-args --mode is exclusive with --borderless and --offscreen\n");
            return 2;
        }
        o.fullscreen = 1;
        o.width = g_mode_w;
        o.height = g_mode_h;
        tri_gdi_mode(&mode_w0, &mode_h0, &mode_hz0);
        tri_kv("display_mode_before", "%dx%d@%d", mode_w0, mode_h0, mode_hz0);
        tri_kv("display_mode_requested", "%dx%d@%d", g_mode_w, g_mode_h, g_mode_hz);
    }
    if (g_hdr) {
        if (g_swap_pref == 2) {
            printf("FAIL d3d11 bad-args --hdr needs a flip-model swap chain, not --swap blt\n");
            return 2;
        }
        g_fmt = g_hdr == 1 ? DXGI_FORMAT_R10G10B10A2_UNORM : DXGI_FORMAT_R16G16B16A16_FLOAT;
        tri_kv("hdr", "%s", g_hdr == 1 ? "hdr10" : "scrgb");
        tri_kv("swap_format", "%s", fmt_name(g_fmt));
    }

    hwnd = tri_create_window(&o, "wintomac d3d11tri");

    hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                           levels, nlevels, D3D11_SDK_VERSION, &dev, &fl, &ctx);
    if (hr == E_INVALIDARG && levels[0] == D3D_FEATURE_LEVEL_11_1)
        hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                               levels + 1, nlevels - 1, D3D11_SDK_VERSION, &dev, &fl, &ctx);
    if (FAILED(hr)) tri_fail("D3D11CreateDevice failed hr=0x%08lx", (unsigned long)hr);
    tri_kv("feature_level", "%s", tri_fl_name(fl));

    hr = ID3D11Device_QueryInterface(dev, &IID_IDXGIDevice, (void **)&dxgidev);
    if (FAILED(hr)) tri_fail("QueryInterface(IDXGIDevice) failed hr=0x%08lx", (unsigned long)hr);
    hr = IDXGIDevice_GetAdapter(dxgidev, &adapter);
    if (FAILED(hr)) tri_fail("IDXGIDevice::GetAdapter failed hr=0x%08lx", (unsigned long)hr);
    IDXGIAdapter_GetDesc(adapter, &ad);
    snprintf(adapter_name, sizeof adapter_name, "%s", tri_utf8(ad.Description));
    tri_kv("adapter_vendor_id", "0x%04x", ad.VendorId);
    tri_kv("adapter_device_id", "0x%04x", ad.DeviceId);
    tri_kv("adapter_dedicated_mb", "%llu", (unsigned long long)(ad.DedicatedVideoMemory >> 20));
    tri_kv("adapter_shared_mb", "%llu", (unsigned long long)(ad.SharedSystemMemory >> 20));
    hr = IDXGIAdapter_GetParent(adapter, &IID_IDXGIFactory, (void **)&factory);
    if (FAILED(hr)) tri_fail("IDXGIAdapter::GetParent(IDXGIFactory) failed hr=0x%08lx", (unsigned long)hr);
    IDXGIFactory_QueryInterface(factory, &IID_IDXGIFactory2, (void **)&factory2);

    if (factory2 && g_swap_pref != 2) {
        DXGI_SWAP_CHAIN_DESC1 d;
        IDXGISwapChain1 *sc1 = NULL;
        memset(&d, 0, sizeof d);
        d.Width = (UINT)o.width;
        d.Height = (UINT)o.height;
        d.Format = g_fmt;
        d.SampleDesc.Count = 1;
        d.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
        d.BufferCount = 2;
        d.Scaling = DXGI_SCALING_STRETCH;
        d.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
        d.AlphaMode = DXGI_ALPHA_MODE_UNSPECIFIED;
        hr = IDXGIFactory2_CreateSwapChainForHwnd(factory2, (IUnknown *)dev, hwnd, &d, NULL, NULL, &sc1);
        if (SUCCEEDED(hr)) { sc = (IDXGISwapChain *)sc1; swap_name = "flip_discard"; }
        else if (g_swap_pref == 1 || g_hdr) tri_fail("%sCreateSwapChainForHwnd(FLIP_DISCARD, %s) failed hr=0x%08lx", g_hdr ? "--hdr: " : "", fmt_name(g_fmt), (unsigned long)hr);
        else tri_kv("note", "flip_discard swap chain failed hr=0x%08lx, falling back to blt", (unsigned long)hr);
    } else if (g_swap_pref == 1 || g_hdr) {
        tri_fail("%sIDXGIFactory2 unavailable; %s needs DXGI 1.2", g_hdr ? "--hdr: " : "", g_hdr ? "a flip-model swap chain" : "flip model");
    }
    if (!sc) {
        DXGI_SWAP_CHAIN_DESC d;
        memset(&d, 0, sizeof d);
        d.BufferDesc.Width = (UINT)o.width;
        d.BufferDesc.Height = (UINT)o.height;
        d.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        d.SampleDesc.Count = 1;
        d.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
        d.BufferCount = 1;
        d.OutputWindow = hwnd;
        d.Windowed = TRUE;
        d.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
        hr = IDXGIFactory_CreateSwapChain(factory, (IUnknown *)dev, &d, &sc);
        if (FAILED(hr)) tri_fail("CreateSwapChain(DISCARD) failed hr=0x%08lx", (unsigned long)hr);
        swap_name = "discard";
    }
    tri_kv("swap_effect", "%s", swap_name);
    IDXGIFactory_MakeWindowAssociation(factory, hwnd, DXGI_MWA_NO_ALT_ENTER);
    create_rtv();
    if (g_hdr) setup_hdr();

    if (o.fullscreen && g_mode_w) {
        /* --mode: the documented DXGI sequence for a mode change (ResizeTarget to the output's
         * closest mode, SetFullscreenState, ResizeTarget with a zero refresh rate, ResizeBuffers). */
        IDXGIOutput *target = NULL;
        DXGI_MODE_DESC want, got;
        UINT nmodes = 0;
        hr = IDXGIAdapter_EnumOutputs(adapter, 0, &target);
        if (FAILED(hr)) tri_fail("--mode: EnumOutputs(0) failed hr=0x%08lx", (unsigned long)hr);
        if (SUCCEEDED(IDXGIOutput_GetDisplayModeList(target, DXGI_FORMAT_R8G8B8A8_UNORM, 0, &nmodes, NULL)))
            tri_kv("dxgi_modes_offered", "%u", nmodes);
        memset(&want, 0, sizeof want);
        want.Width = (UINT)g_mode_w;
        want.Height = (UINT)g_mode_h;
        want.RefreshRate.Numerator = (UINT)g_mode_hz;
        want.RefreshRate.Denominator = g_mode_hz ? 1 : 0;
        want.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        hr = IDXGIOutput_FindClosestMatchingMode(target, &want, &got, (IUnknown *)dev);
        if (FAILED(hr)) tri_fail("--mode: FindClosestMatchingMode(%dx%d) failed hr=0x%08lx", g_mode_w, g_mode_h, (unsigned long)hr);
        tri_kv("dxgi_mode", "%ux%u@%u/%u", got.Width, got.Height, got.RefreshRate.Numerator, got.RefreshRate.Denominator);
        tri_kv("dxgi_mode_exact", "%d", got.Width == (UINT)g_mode_w && got.Height == (UINT)g_mode_h);
        tri_mode_guard(1);
        hr = IDXGISwapChain_ResizeTarget(sc, &got);
        if (FAILED(hr)) tri_fail("--mode: ResizeTarget(%ux%u) failed hr=0x%08lx", got.Width, got.Height, (unsigned long)hr);
        hr = IDXGISwapChain_SetFullscreenState(sc, TRUE, target);
        if (FAILED(hr)) tri_fail("SetFullscreenState(TRUE) failed hr=0x%08lx", (unsigned long)hr);
        g_fs_active = 1;
        tri_on_fail(fail_cleanup);
        got.RefreshRate.Numerator = 0;
        got.RefreshRate.Denominator = 0;
        IDXGISwapChain_ResizeTarget(sc, &got);
        tri_pump();
        resize_buffers();
        tri_take_resized();
        IDXGIOutput_Release(target);
        tri_print_display("display_mode_now", "desktop_now");
    } else if (o.fullscreen) {
        hr = IDXGISwapChain_SetFullscreenState(sc, TRUE, NULL);
        if (FAILED(hr)) tri_fail("SetFullscreenState(TRUE) failed hr=0x%08lx", (unsigned long)hr);
        g_fs_active = 1;
        tri_on_fail(fail_cleanup);
        tri_pump();
        resize_buffers();
        tri_take_resized();
    }
    if (SUCCEEDED(IDXGISwapChain_GetContainingOutput(sc, &output))) {
        DXGI_OUTPUT_DESC od;
        IDXGIOutput_GetDesc(output, &od);
        tri_kv("output", "%s %ldx%ld", tri_utf8(od.DeviceName),
               od.DesktopCoordinates.right - od.DesktopCoordinates.left,
               od.DesktopCoordinates.bottom - od.DesktopCoordinates.top);
        if (g_hdr) print_output_hdr(output);
        IDXGIOutput_Release(output);
    }

    if (fl >= D3D_FEATURE_LEVEL_11_0) { vs_prof = "vs_5_0"; ps_prof = "ps_5_0"; }
    else if (fl >= D3D_FEATURE_LEVEL_10_0) { vs_prof = "vs_4_0"; ps_prof = "ps_4_0"; }
    else if (fl >= D3D_FEATURE_LEVEL_9_3) { vs_prof = "vs_4_0_level_9_3"; ps_prof = "ps_4_0_level_9_3"; }
    else { vs_prof = "vs_4_0_level_9_1"; ps_prof = "ps_4_0_level_9_1"; }
    if (g_profile) {
        snprintf(vs_buf, sizeof vs_buf, "vs_%s", g_profile);
        snprintf(ps_buf, sizeof ps_buf, "ps_%s", g_profile);
        vs_prof = vs_buf;
        ps_prof = ps_buf;
    }
    tri_kv("shader_profile", "%s/%s", vs_prof, ps_prof);
    compile = tri_load_d3dcompile();
    vsb = tri_compile(compile, "vs_main", vs_prof);
    psb = tri_compile(compile, "ps_main", ps_prof);

    hr = ID3D11Device_CreateVertexShader(dev, ID3D10Blob_GetBufferPointer(vsb), ID3D10Blob_GetBufferSize(vsb), NULL, &vs);
    if (FAILED(hr) && fl < D3D_FEATURE_LEVEL_10_0)
        tri_kv("hint", "9_x devices need the SM2 'Aon9' chunk inside the DXBC; Wine's d3dcompiler (vkd3d) does not emit it, "
                       "so this is expected on wined3d. Use DXMT/D3DMetal/DXVK for D3D11.");
    if (FAILED(hr)) tri_fail("CreateVertexShader(%s) failed hr=0x%08lx at feature level %s", vs_prof, (unsigned long)hr, tri_fl_name(fl));
    hr = ID3D11Device_CreatePixelShader(dev, ID3D10Blob_GetBufferPointer(psb), ID3D10Blob_GetBufferSize(psb), NULL, &ps);
    if (FAILED(hr)) tri_fail("CreatePixelShader(%s) failed hr=0x%08lx at feature level %s", ps_prof, (unsigned long)hr, tri_fl_name(fl));
    hr = ID3D11Device_CreateInputLayout(dev, elems, 2, ID3D10Blob_GetBufferPointer(vsb), ID3D10Blob_GetBufferSize(vsb), &il);
    if (FAILED(hr)) tri_fail("CreateInputLayout failed hr=0x%08lx", (unsigned long)hr);

    memset(&bd, 0, sizeof bd);
    bd.ByteWidth = sizeof tri_vertices;
    bd.Usage = D3D11_USAGE_IMMUTABLE;
    bd.BindFlags = D3D11_BIND_VERTEX_BUFFER;
    memset(&sd, 0, sizeof sd);
    sd.pSysMem = tri_vertices;
    hr = ID3D11Device_CreateBuffer(dev, &bd, &sd, &vb);
    if (FAILED(hr)) tri_fail("CreateBuffer(vertex) failed hr=0x%08lx", (unsigned long)hr);

    memset(&bd, 0, sizeof bd);
    bd.ByteWidth = 16;
    bd.Usage = D3D11_USAGE_DYNAMIC;
    bd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
    hr = ID3D11Device_CreateBuffer(dev, &bd, NULL, &cb);
    if (FAILED(hr)) tri_fail("CreateBuffer(constant) failed hr=0x%08lx", (unsigned long)hr);

    memset(&rsd, 0, sizeof rsd);
    rsd.FillMode = D3D11_FILL_SOLID;
    rsd.CullMode = D3D11_CULL_NONE;
    rsd.DepthClipEnable = TRUE;
    hr = ID3D11Device_CreateRasterizerState(dev, &rsd, &rs);
    if (FAILED(hr)) tri_fail("CreateRasterizerState failed hr=0x%08lx", (unsigned long)hr);

    tri_loop_begin(&o);
    for (frame = 0; frame < o.frames && tri_pump(); frame++) {
        float rot[4], clear[4];
        double t = tri_anim_time();
        D3D11_MAPPED_SUBRESOURCE ms;
        D3D11_VIEWPORT vp;

        if (tri_take_resized()) resize_buffers();
        tri_rotation(rot, (int)bbw, (int)bbh);
        hr = ID3D11DeviceContext_Map(ctx, (ID3D11Resource *)cb, 0, D3D11_MAP_WRITE_DISCARD, 0, &ms);
        if (FAILED(hr)) tri_fail("Map(constant buffer) failed hr=0x%08lx", (unsigned long)hr);
        memcpy(ms.pData, rot, sizeof rot);
        ID3D11DeviceContext_Unmap(ctx, (ID3D11Resource *)cb, 0);

        clear[0] = 0.08f; clear[1] = 0.08f; clear[2] = (float)(0.16 + 0.1 * sin(t)); clear[3] = 1.0f;
        vp.TopLeftX = 0; vp.TopLeftY = 0; vp.Width = (float)bbw; vp.Height = (float)bbh;
        vp.MinDepth = 0; vp.MaxDepth = 1;
        ID3D11DeviceContext_OMSetRenderTargets(ctx, 1, &rtv, NULL);
        ID3D11DeviceContext_RSSetViewports(ctx, 1, &vp);
        ID3D11DeviceContext_RSSetState(ctx, rs);
        ID3D11DeviceContext_ClearRenderTargetView(ctx, rtv, clear);
        ID3D11DeviceContext_IASetInputLayout(ctx, il);
        ID3D11DeviceContext_IASetPrimitiveTopology(ctx, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ID3D11DeviceContext_IASetVertexBuffers(ctx, 0, 1, &vb, &stride, &offset);
        ID3D11DeviceContext_VSSetShader(ctx, vs, NULL, 0);
        ID3D11DeviceContext_VSSetConstantBuffers(ctx, 0, 1, &cb);
        ID3D11DeviceContext_PSSetShader(ctx, ps, NULL, 0);
        ID3D11DeviceContext_Draw(ctx, 3, 0);
        {
            const char *tag = tri_readback_tag(&o, frame);
            if (tag) readback(tag, tri_rgb8(clear[0], clear[1], clear[2]));
        }
        check_present(IDXGISwapChain_Present(sc, o.vsync ? 1 : 0, 0));
        tri_frame_done();
    }

    if (g_mode_w && g_fs_active) {
        /* --mode: leave fullscreen before the verdict, so the restore keys come before PASS. */
        IDXGISwapChain_SetFullscreenState(sc, FALSE, NULL);
        g_fs_active = 0;
        tri_check_mode_restored(mode_w0, mode_h0);
        tri_mode_guard(0);
    }
    tri_report(&o, adapter_name, (int)bbw, (int)bbh);

    if (g_fs_active) IDXGISwapChain_SetFullscreenState(sc, FALSE, NULL);
    ID3D11DeviceContext_ClearState(ctx);
    ID3D11RasterizerState_Release(rs);
    ID3D11Buffer_Release(cb);
    ID3D11Buffer_Release(vb);
    ID3D11InputLayout_Release(il);
    ID3D11PixelShader_Release(ps);
    ID3D11VertexShader_Release(vs);
    ID3D10Blob_Release(vsb);
    ID3D10Blob_Release(psb);
    ID3D11RenderTargetView_Release(rtv);
    IDXGISwapChain_Release(sc);
    if (factory2) IDXGIFactory2_Release(factory2);
    IDXGIFactory_Release(factory);
    IDXGIAdapter_Release(adapter);
    IDXGIDevice_Release(dxgidev);
    ID3D11DeviceContext_Release(ctx);
    ID3D11Device_Release(dev);
    DestroyWindow(hwnd);
    return 0;
}
