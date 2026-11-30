/* d3d11tri.exe: animated triangle through Direct3D 11 + DXGI.
 * Creates the device with the highest available feature level (11_1 .. 9_1),
 * compiles HLSL at runtime with a profile that matches that level, and uses a
 * flip-model swap chain (falls back to the legacy blt model).
 *   --swap flip|blt   force the swap effect (default: flip, fall back to blt)
 *   --maxfl 9_3       cap the requested feature level (e.g. 9_1, 10_0, 11_0)
 *   --profile P       force the HLSL profile suffix for both shaders, e.g.
 *                     5_0, 4_0, 4_0_level_9_3 (default: derived from the level)
 */
#define COBJMACROS
#include "common.h"
#include <d3d11.h>
#include <dxgi1_2.h>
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

static void check_present(HRESULT hr)
{
    if (hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET)
        tri_fail("Present: device removed hr=0x%08lx reason=0x%08lx", (unsigned long)hr,
                 (unsigned long)ID3D11Device_GetDeviceRemovedReason(dev));
    if (FAILED(hr)) tri_fail("Present failed hr=0x%08lx", (unsigned long)hr);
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
    int frame;
    static const D3D11_INPUT_ELEMENT_DESC elems[] = {
        { "POSITION", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0 },
        { "COLOR", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 8, D3D11_INPUT_PER_VERTEX_DATA, 0 },
    };

    tri_init(&o, "d3d11", argc, argv, extra_args, "[--swap flip|blt] [--maxfl 9_1|9_3|10_0|11_0|11_1] [--profile 5_0|4_0|4_0_level_9_3]");
    while (nlevels > 1 && levels[0] > g_maxfl) { levels++; nlevels--; }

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
        d.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        d.SampleDesc.Count = 1;
        d.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
        d.BufferCount = 2;
        d.Scaling = DXGI_SCALING_STRETCH;
        d.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
        d.AlphaMode = DXGI_ALPHA_MODE_UNSPECIFIED;
        hr = IDXGIFactory2_CreateSwapChainForHwnd(factory2, (IUnknown *)dev, hwnd, &d, NULL, NULL, &sc1);
        if (SUCCEEDED(hr)) { sc = (IDXGISwapChain *)sc1; swap_name = "flip_discard"; }
        else if (g_swap_pref == 1) tri_fail("CreateSwapChainForHwnd(FLIP_DISCARD) failed hr=0x%08lx", (unsigned long)hr);
        else tri_kv("note", "flip_discard swap chain failed hr=0x%08lx, falling back to blt", (unsigned long)hr);
    } else if (g_swap_pref == 1) {
        tri_fail("IDXGIFactory2 unavailable; flip model needs DXGI 1.2");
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

    if (o.fullscreen) {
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
        check_present(IDXGISwapChain_Present(sc, o.vsync ? 1 : 0, 0));
        tri_frame_done();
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
