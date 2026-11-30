/* d3d12tri.exe: animated triangle through Direct3D 12 + DXGI 1.4.
 * Feature level 11_0 device on the first hardware adapter, flip-discard swap
 * chain with 2 back buffers, root constants for the rotation, vs_5_0/ps_5_0
 * HLSL compiled at runtime through d3dcompiler_47.dll.
 *   --adapter N   use DXGI adapter index N instead of the first hardware one
 * Frames 0 and N-1 copy the centre and corner pixels of the back buffer into a
 * readback buffer, wait for the GPU, and check them before Present (common.h
 * "Back-buffer readback").
 */
#define COBJMACROS
#define WIDL_C_INLINE_WRAPPERS
#include "common.h"
#include <d3d12.h>
#include <dxgi1_4.h>
#include <math.h>
#include <string.h>
#include "d3dshared.h"

#define NBUF 2

static ID3D12Device *dev;
static ID3D12CommandQueue *queue;
static IDXGISwapChain3 *sc;
static ID3D12DescriptorHeap *rtv_heap;
static UINT rtv_inc;
static ID3D12Resource *bbuf[NBUF];
static ID3D12CommandAllocator *alloc[NBUF];
static ID3D12GraphicsCommandList *cl;
static ID3D12Fence *fence;
static UINT64 fence_vals[NBUF], fence_next = 1;
static HANDLE fence_ev;
static UINT bbw, bbh;
static int g_fs_active;
static int g_adapter = -1;
static ID3D12Resource *rb_buf;   /* readback heap: two 1x1 placed footprints at 0 and 512 */

static int extra_args(int argc, char **argv, int *i)
{
    const char *v;
    if ((v = tri_arg_value(argc, argv, i, "--adapter"))) return tri_parse_int(v, &g_adapter) && g_adapter >= 0;
    return 0;
}

static void fail_cleanup(void)
{
    if (sc && g_fs_active) IDXGISwapChain3_SetFullscreenState(sc, FALSE, NULL);
}

static void wait_value(UINT64 v)
{
    if (ID3D12Fence_GetCompletedValue(fence) >= v) return;
    ID3D12Fence_SetEventOnCompletion(fence, v, fence_ev);
    if (WaitForSingleObject(fence_ev, 10000) != WAIT_OBJECT_0)
        tri_fail("GPU fence wait timed out (value %llu, completed %llu, removed reason 0x%08lx)",
                 (unsigned long long)v, (unsigned long long)ID3D12Fence_GetCompletedValue(fence),
                 (unsigned long)ID3D12Device_GetDeviceRemovedReason(dev));
}

static void wait_idle(void)
{
    UINT64 v = fence_next++;
    ID3D12CommandQueue_Signal(queue, fence, v);
    wait_value(v);
}

static void create_rtvs(void)
{
    D3D12_CPU_DESCRIPTOR_HANDLE h = ID3D12DescriptorHeap_GetCPUDescriptorHandleForHeapStart(rtv_heap);
    D3D12_RESOURCE_DESC d;
    UINT i;
    for (i = 0; i < NBUF; i++) {
        HRESULT hr = IDXGISwapChain3_GetBuffer(sc, i, &IID_ID3D12Resource, (void **)&bbuf[i]);
        if (FAILED(hr)) tri_fail("GetBuffer(%u) failed hr=0x%08lx", i, (unsigned long)hr);
        ID3D12Device_CreateRenderTargetView(dev, bbuf[i], NULL, h);
        h.ptr += rtv_inc;
    }
    d = ID3D12Resource_GetDesc(bbuf[0]);
    bbw = (UINT)d.Width;
    bbh = d.Height;
}

static void resize_buffers(void)
{
    HRESULT hr;
    UINT i;
    wait_idle();
    for (i = 0; i < NBUF; i++) {
        if (bbuf[i]) { ID3D12Resource_Release(bbuf[i]); bbuf[i] = NULL; }
        fence_vals[i] = 0;
    }
    hr = IDXGISwapChain3_ResizeBuffers(sc, 0, 0, 0, DXGI_FORMAT_UNKNOWN, 0);
    if (FAILED(hr)) tri_fail("ResizeBuffers failed hr=0x%08lx", (unsigned long)hr);
    create_rtvs();
}

static void transition(ID3D12Resource *r, D3D12_RESOURCE_STATES before, D3D12_RESOURCE_STATES after)
{
    D3D12_RESOURCE_BARRIER b;
    memset(&b, 0, sizeof b);
    b.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    b.Flags = D3D12_RESOURCE_BARRIER_FLAG_NONE;
    b.Transition.pResource = r;
    b.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    b.Transition.StateBefore = before;
    b.Transition.StateAfter = after;
    ID3D12GraphicsCommandList_ResourceBarrier(cl, 1, &b);
}

#define RB_PITCH 256u   /* D3D12_TEXTURE_DATA_PITCH_ALIGNMENT */
#define RB_STRIDE 512u  /* D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT */

static void create_readback_buffer(void)
{
    D3D12_HEAP_PROPERTIES hp;
    D3D12_RESOURCE_DESC rd;
    HRESULT hr;
    memset(&hp, 0, sizeof hp);
    hp.Type = D3D12_HEAP_TYPE_READBACK;
    hp.CreationNodeMask = 1;
    hp.VisibleNodeMask = 1;
    memset(&rd, 0, sizeof rd);
    rd.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    rd.Width = 2 * RB_STRIDE;
    rd.Height = 1;
    rd.DepthOrArraySize = 1;
    rd.MipLevels = 1;
    rd.Format = DXGI_FORMAT_UNKNOWN;
    rd.SampleDesc.Count = 1;
    rd.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    hr = ID3D12Device_CreateCommittedResource(dev, &hp, D3D12_HEAP_FLAG_NONE, &rd, D3D12_RESOURCE_STATE_COPY_DEST,
                                              NULL, &IID_ID3D12Resource, (void **)&rb_buf);
    if (FAILED(hr)) tri_fail("CreateCommittedResource(readback buffer) failed hr=0x%08lx", (unsigned long)hr);
}

/* Records the copies of the centre and corner pixels of `bb` (in COPY_SOURCE). */
static void record_readback(ID3D12Resource *bb)
{
    int i;
    for (i = 0; i < 2; i++) {
        D3D12_TEXTURE_COPY_LOCATION dst, src;
        D3D12_BOX box;
        UINT x = i == 0 ? bbw / 2 : 2, y = i == 0 ? bbh / 2 : 2;
        memset(&dst, 0, sizeof dst);
        dst.pResource = rb_buf;
        dst.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
        dst.PlacedFootprint.Offset = (UINT64)i * RB_STRIDE;
        dst.PlacedFootprint.Footprint.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        dst.PlacedFootprint.Footprint.Width = 1;
        dst.PlacedFootprint.Footprint.Height = 1;
        dst.PlacedFootprint.Footprint.Depth = 1;
        dst.PlacedFootprint.Footprint.RowPitch = RB_PITCH;
        memset(&src, 0, sizeof src);
        src.pResource = bb;
        src.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
        src.SubresourceIndex = 0;
        box.left = x; box.right = x + 1; box.top = y; box.bottom = y + 1; box.front = 0; box.back = 1;
        ID3D12GraphicsCommandList_CopyTextureRegion(cl, &dst, 0, 0, 0, &src, &box);
    }
}

/* After the GPU finished the frame: reads the two pixels and checks them. */
static void check_readback(const char *tag, unsigned clear)
{
    D3D12_RANGE r = { 0, 2 * RB_STRIDE }, none = { 0, 0 };
    const BYTE *p;
    unsigned px[2];
    int i;
    HRESULT hr = ID3D12Resource_Map(rb_buf, 0, &r, (void **)&p);
    if (FAILED(hr)) tri_fail("readback %s: Map(readback buffer) failed hr=0x%08lx", tag, (unsigned long)hr);
    for (i = 0; i < 2; i++) {
        const BYTE *q = p + (size_t)i * RB_STRIDE;
        px[i] = ((unsigned)q[0] << 16) | ((unsigned)q[1] << 8) | q[2];
    }
    ID3D12Resource_Unmap(rb_buf, 0, &none);
    tri_readback_check(tag, px[0], px[1], clear);
}

int main(int argc, char **argv)
{
    tri_opts o;
    HWND hwnd;
    HRESULT hr, last_hr = E_FAIL;
    IDXGIFactory4 *factory;
    IDXGIAdapter1 *adapter = NULL;
    DXGI_ADAPTER_DESC1 ad;
    D3D12_COMMAND_QUEUE_DESC qd;
    DXGI_SWAP_CHAIN_DESC1 scd;
    IDXGISwapChain1 *sc1;
    D3D12_DESCRIPTOR_HEAP_DESC hd;
    D3D12_ROOT_PARAMETER rp;
    D3D12_ROOT_SIGNATURE_DESC rsd;
    ID3DBlob *sig = NULL, *err = NULL, *vsb, *psb;
    ID3D12RootSignature *rootsig;
    D3D12_GRAPHICS_PIPELINE_STATE_DESC pd;
    ID3D12PipelineState *pso;
    D3D12_HEAP_PROPERTIES hp;
    D3D12_RESOURCE_DESC rd;
    ID3D12Resource *vb;
    D3D12_VERTEX_BUFFER_VIEW vbv;
    D3D12_RANGE no_read = { 0, 0 };
    D3D12_FEATURE_DATA_FEATURE_LEVELS fls;
    D3D12_FEATURE_DATA_SHADER_MODEL smd;
    tri_D3DCompile_fn compile;
    void *map;
    char adapter_name[256];
    UINT i;
    int frame, sm;
    static const D3D_FEATURE_LEVEL req_levels[] = {
        D3D_FEATURE_LEVEL_12_2, D3D_FEATURE_LEVEL_12_1, D3D_FEATURE_LEVEL_12_0,
        D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0,
    };
    static const D3D12_INPUT_ELEMENT_DESC elems[] = {
        { "POSITION", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 0, D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, 0 },
        { "COLOR", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 8, D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, 0 },
    };

    tri_init(&o, "d3d12", argc, argv, extra_args, "[--adapter N]");
    hwnd = tri_create_window(&o, "wintomac d3d12tri");

    hr = CreateDXGIFactory1(&IID_IDXGIFactory4, (void **)&factory);
    if (FAILED(hr)) tri_fail("CreateDXGIFactory1(IDXGIFactory4) failed hr=0x%08lx", (unsigned long)hr);

    for (i = 0; IDXGIFactory4_EnumAdapters1(factory, i, &adapter) != DXGI_ERROR_NOT_FOUND; i++) {
        IDXGIAdapter1_GetDesc1(adapter, &ad);
        tri_kv("dxgi_adapter", "%u %s%s", i, tri_utf8(ad.Description),
               (ad.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) ? " (software)" : "");
        if ((g_adapter >= 0 && (UINT)g_adapter != i) ||
            (g_adapter < 0 && (ad.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)) || dev) {
            IDXGIAdapter1_Release(adapter);
            continue;
        }
        hr = D3D12CreateDevice((IUnknown *)adapter, D3D_FEATURE_LEVEL_11_0, &IID_ID3D12Device, (void **)&dev);
        if (SUCCEEDED(hr)) {
            snprintf(adapter_name, sizeof adapter_name, "%s", tri_utf8(ad.Description));
            tri_kv("adapter_vendor_id", "0x%04x", ad.VendorId);
            tri_kv("adapter_device_id", "0x%04x", ad.DeviceId);
            tri_kv("adapter_dedicated_mb", "%llu", (unsigned long long)(ad.DedicatedVideoMemory >> 20));
        } else {
            last_hr = hr;
        }
        IDXGIAdapter1_Release(adapter);
    }
    if (!dev) tri_fail("D3D12CreateDevice(FL 11_0) failed on every adapter, last hr=0x%08lx", (unsigned long)last_hr);

    memset(&fls, 0, sizeof fls);
    fls.NumFeatureLevels = sizeof req_levels / sizeof req_levels[0];
    fls.pFeatureLevelsRequested = req_levels;
    if (SUCCEEDED(ID3D12Device_CheckFeatureSupport(dev, D3D12_FEATURE_FEATURE_LEVELS, &fls, sizeof fls)))
        tri_kv("feature_level_max", "%s", tri_fl_name(fls.MaxSupportedFeatureLevel));
    for (sm = 0x67; sm >= 0x51; sm = (sm == 0x60) ? 0x51 : sm - 1) {
        smd.HighestShaderModel = (D3D_SHADER_MODEL)sm;
        if (SUCCEEDED(ID3D12Device_CheckFeatureSupport(dev, D3D12_FEATURE_SHADER_MODEL, &smd, sizeof smd))) {
            tri_kv("shader_model_max", "%d.%d", (int)smd.HighestShaderModel >> 4, (int)smd.HighestShaderModel & 0xf);
            break;
        }
        if (sm == 0x51) break;
    }

    memset(&qd, 0, sizeof qd);
    qd.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    hr = ID3D12Device_CreateCommandQueue(dev, &qd, &IID_ID3D12CommandQueue, (void **)&queue);
    if (FAILED(hr)) tri_fail("CreateCommandQueue failed hr=0x%08lx", (unsigned long)hr);

    memset(&scd, 0, sizeof scd);
    scd.Width = (UINT)o.width;
    scd.Height = (UINT)o.height;
    scd.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    scd.SampleDesc.Count = 1;
    scd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    scd.BufferCount = NBUF;
    scd.Scaling = DXGI_SCALING_STRETCH;
    scd.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    scd.AlphaMode = DXGI_ALPHA_MODE_UNSPECIFIED;
    hr = IDXGIFactory4_CreateSwapChainForHwnd(factory, (IUnknown *)queue, hwnd, &scd, NULL, NULL, &sc1);
    if (FAILED(hr)) tri_fail("CreateSwapChainForHwnd failed hr=0x%08lx", (unsigned long)hr);
    hr = IDXGISwapChain1_QueryInterface(sc1, &IID_IDXGISwapChain3, (void **)&sc);
    IDXGISwapChain1_Release(sc1);
    if (FAILED(hr)) tri_fail("QueryInterface(IDXGISwapChain3) failed hr=0x%08lx", (unsigned long)hr);
    tri_kv("swap_effect", "flip_discard");
    IDXGIFactory4_MakeWindowAssociation(factory, hwnd, DXGI_MWA_NO_ALT_ENTER);

    memset(&hd, 0, sizeof hd);
    hd.Type = D3D12_DESCRIPTOR_HEAP_TYPE_RTV;
    hd.NumDescriptors = NBUF;
    hr = ID3D12Device_CreateDescriptorHeap(dev, &hd, &IID_ID3D12DescriptorHeap, (void **)&rtv_heap);
    if (FAILED(hr)) tri_fail("CreateDescriptorHeap failed hr=0x%08lx", (unsigned long)hr);
    rtv_inc = ID3D12Device_GetDescriptorHandleIncrementSize(dev, D3D12_DESCRIPTOR_HEAP_TYPE_RTV);

    hr = ID3D12Device_CreateFence(dev, 0, D3D12_FENCE_FLAG_NONE, &IID_ID3D12Fence, (void **)&fence);
    if (FAILED(hr)) tri_fail("CreateFence failed hr=0x%08lx", (unsigned long)hr);
    fence_ev = CreateEventA(NULL, FALSE, FALSE, NULL);

    create_rtvs();
    if (o.fullscreen) {
        hr = IDXGISwapChain3_SetFullscreenState(sc, TRUE, NULL);
        if (FAILED(hr)) tri_fail("SetFullscreenState(TRUE) failed hr=0x%08lx", (unsigned long)hr);
        g_fs_active = 1;
        tri_on_fail(fail_cleanup);
        tri_pump();
        resize_buffers();
        tri_take_resized();
    }

    for (i = 0; i < NBUF; i++) {
        hr = ID3D12Device_CreateCommandAllocator(dev, D3D12_COMMAND_LIST_TYPE_DIRECT, &IID_ID3D12CommandAllocator, (void **)&alloc[i]);
        if (FAILED(hr)) tri_fail("CreateCommandAllocator failed hr=0x%08lx", (unsigned long)hr);
    }

    memset(&rp, 0, sizeof rp);
    rp.ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    rp.Constants.ShaderRegister = 0;
    rp.Constants.RegisterSpace = 0;
    rp.Constants.Num32BitValues = 4;
    rp.ShaderVisibility = D3D12_SHADER_VISIBILITY_VERTEX;
    memset(&rsd, 0, sizeof rsd);
    rsd.NumParameters = 1;
    rsd.pParameters = &rp;
    rsd.Flags = D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT;
    hr = D3D12SerializeRootSignature(&rsd, D3D_ROOT_SIGNATURE_VERSION_1, &sig, &err);
    if (FAILED(hr)) tri_fail("D3D12SerializeRootSignature failed hr=0x%08lx: %s", (unsigned long)hr,
                             err ? (const char *)ID3D10Blob_GetBufferPointer(err) : "");
    hr = ID3D12Device_CreateRootSignature(dev, 0, ID3D10Blob_GetBufferPointer(sig), ID3D10Blob_GetBufferSize(sig),
                                          &IID_ID3D12RootSignature, (void **)&rootsig);
    if (FAILED(hr)) tri_fail("CreateRootSignature failed hr=0x%08lx", (unsigned long)hr);

    tri_kv("shader_profile", "vs_5_0/ps_5_0");
    compile = tri_load_d3dcompile();
    vsb = tri_compile(compile, "vs_main", "vs_5_0");
    psb = tri_compile(compile, "ps_main", "ps_5_0");

    memset(&pd, 0, sizeof pd);
    pd.pRootSignature = rootsig;
    pd.VS.pShaderBytecode = ID3D10Blob_GetBufferPointer(vsb);
    pd.VS.BytecodeLength = ID3D10Blob_GetBufferSize(vsb);
    pd.PS.pShaderBytecode = ID3D10Blob_GetBufferPointer(psb);
    pd.PS.BytecodeLength = ID3D10Blob_GetBufferSize(psb);
    pd.BlendState.RenderTarget[0].SrcBlend = D3D12_BLEND_ONE;
    pd.BlendState.RenderTarget[0].DestBlend = D3D12_BLEND_ZERO;
    pd.BlendState.RenderTarget[0].BlendOp = D3D12_BLEND_OP_ADD;
    pd.BlendState.RenderTarget[0].SrcBlendAlpha = D3D12_BLEND_ONE;
    pd.BlendState.RenderTarget[0].DestBlendAlpha = D3D12_BLEND_ZERO;
    pd.BlendState.RenderTarget[0].BlendOpAlpha = D3D12_BLEND_OP_ADD;
    pd.BlendState.RenderTarget[0].LogicOp = D3D12_LOGIC_OP_NOOP;
    pd.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL;
    pd.SampleMask = 0xffffffffu;
    pd.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
    pd.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
    pd.RasterizerState.DepthClipEnable = TRUE;
    pd.DepthStencilState.DepthEnable = FALSE;
    pd.DepthStencilState.StencilEnable = FALSE;
    pd.InputLayout.pInputElementDescs = elems;
    pd.InputLayout.NumElements = 2;
    pd.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    pd.NumRenderTargets = 1;
    pd.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    pd.DSVFormat = DXGI_FORMAT_UNKNOWN;
    pd.SampleDesc.Count = 1;
    hr = ID3D12Device_CreateGraphicsPipelineState(dev, &pd, &IID_ID3D12PipelineState, (void **)&pso);
    if (FAILED(hr)) tri_fail("CreateGraphicsPipelineState failed hr=0x%08lx", (unsigned long)hr);

    hr = ID3D12Device_CreateCommandList(dev, 0, D3D12_COMMAND_LIST_TYPE_DIRECT, alloc[0], pso,
                                        &IID_ID3D12GraphicsCommandList, (void **)&cl);
    if (FAILED(hr)) tri_fail("CreateCommandList failed hr=0x%08lx", (unsigned long)hr);
    ID3D12GraphicsCommandList_Close(cl);

    memset(&hp, 0, sizeof hp);
    hp.Type = D3D12_HEAP_TYPE_UPLOAD;
    hp.CreationNodeMask = 1;
    hp.VisibleNodeMask = 1;
    memset(&rd, 0, sizeof rd);
    rd.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    rd.Width = sizeof tri_vertices;
    rd.Height = 1;
    rd.DepthOrArraySize = 1;
    rd.MipLevels = 1;
    rd.Format = DXGI_FORMAT_UNKNOWN;
    rd.SampleDesc.Count = 1;
    rd.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    hr = ID3D12Device_CreateCommittedResource(dev, &hp, D3D12_HEAP_FLAG_NONE, &rd, D3D12_RESOURCE_STATE_GENERIC_READ,
                                              NULL, &IID_ID3D12Resource, (void **)&vb);
    if (FAILED(hr)) tri_fail("CreateCommittedResource(vertex buffer) failed hr=0x%08lx", (unsigned long)hr);
    hr = ID3D12Resource_Map(vb, 0, &no_read, &map);
    if (FAILED(hr)) tri_fail("Map(vertex buffer) failed hr=0x%08lx", (unsigned long)hr);
    memcpy(map, tri_vertices, sizeof tri_vertices);
    ID3D12Resource_Unmap(vb, 0, NULL);
    vbv.BufferLocation = ID3D12Resource_GetGPUVirtualAddress(vb);
    vbv.SizeInBytes = sizeof tri_vertices;
    vbv.StrideInBytes = sizeof(tri_vertex);
    if (!o.no_readback) create_readback_buffer();

    tri_loop_begin(&o);
    for (frame = 0; frame < o.frames && tri_pump(); frame++) {
        float rot[4], clear[4];
        double t = tri_anim_time();
        UINT fi;
        D3D12_CPU_DESCRIPTOR_HANDLE h;
        D3D12_VIEWPORT vp;
        D3D12_RECT sr;
        ID3D12CommandList *lists[1];
        UINT64 v;
        const char *rb_tag = tri_readback_tag(&o, frame);

        if (tri_take_resized()) resize_buffers();
        fi = IDXGISwapChain3_GetCurrentBackBufferIndex(sc);
        wait_value(fence_vals[fi]);
        tri_rotation(rot, (int)bbw, (int)bbh);

        hr = ID3D12CommandAllocator_Reset(alloc[fi]);
        if (FAILED(hr)) tri_fail("CommandAllocator::Reset failed hr=0x%08lx", (unsigned long)hr);
        hr = ID3D12GraphicsCommandList_Reset(cl, alloc[fi], pso);
        if (FAILED(hr)) tri_fail("CommandList::Reset failed hr=0x%08lx", (unsigned long)hr);

        transition(bbuf[fi], D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET);
        h = ID3D12DescriptorHeap_GetCPUDescriptorHandleForHeapStart(rtv_heap);
        h.ptr += (SIZE_T)fi * rtv_inc;
        clear[0] = 0.08f; clear[1] = 0.08f; clear[2] = (float)(0.16 + 0.1 * sin(t)); clear[3] = 1.0f;
        vp.TopLeftX = 0; vp.TopLeftY = 0; vp.Width = (float)bbw; vp.Height = (float)bbh;
        vp.MinDepth = 0; vp.MaxDepth = 1;
        sr.left = 0; sr.top = 0; sr.right = (LONG)bbw; sr.bottom = (LONG)bbh;
        ID3D12GraphicsCommandList_OMSetRenderTargets(cl, 1, &h, FALSE, NULL);
        ID3D12GraphicsCommandList_ClearRenderTargetView(cl, h, clear, 0, NULL);
        ID3D12GraphicsCommandList_SetGraphicsRootSignature(cl, rootsig);
        ID3D12GraphicsCommandList_SetGraphicsRoot32BitConstants(cl, 0, 4, rot, 0);
        ID3D12GraphicsCommandList_RSSetViewports(cl, 1, &vp);
        ID3D12GraphicsCommandList_RSSetScissorRects(cl, 1, &sr);
        ID3D12GraphicsCommandList_IASetPrimitiveTopology(cl, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ID3D12GraphicsCommandList_IASetVertexBuffers(cl, 0, 1, &vbv);
        ID3D12GraphicsCommandList_DrawInstanced(cl, 3, 1, 0, 0);
        if (rb_tag) {
            transition(bbuf[fi], D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE);
            record_readback(bbuf[fi]);
            transition(bbuf[fi], D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT);
        } else {
            transition(bbuf[fi], D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT);
        }
        hr = ID3D12GraphicsCommandList_Close(cl);
        if (FAILED(hr)) tri_fail("CommandList::Close failed hr=0x%08lx", (unsigned long)hr);
        lists[0] = (ID3D12CommandList *)cl;
        ID3D12CommandQueue_ExecuteCommandLists(queue, 1, lists);
        if (rb_tag) {
            wait_idle();
            check_readback(rb_tag, tri_rgb8(clear[0], clear[1], clear[2]));
        }

        hr = IDXGISwapChain3_Present(sc, o.vsync ? 1 : 0, 0);
        if (hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET)
            tri_fail("Present: device removed hr=0x%08lx reason=0x%08lx", (unsigned long)hr,
                     (unsigned long)ID3D12Device_GetDeviceRemovedReason(dev));
        if (FAILED(hr)) tri_fail("Present failed hr=0x%08lx", (unsigned long)hr);
        v = fence_next++;
        ID3D12CommandQueue_Signal(queue, fence, v);
        fence_vals[fi] = v;
        tri_frame_done();
    }
    wait_idle();

    tri_report(&o, adapter_name, (int)bbw, (int)bbh);

    if (g_fs_active) IDXGISwapChain3_SetFullscreenState(sc, FALSE, NULL);
    ID3D12Resource_Release(vb);
    if (rb_buf) ID3D12Resource_Release(rb_buf);
    ID3D12GraphicsCommandList_Release(cl);
    ID3D12PipelineState_Release(pso);
    ID3D12RootSignature_Release(rootsig);
    ID3D10Blob_Release(vsb);
    ID3D10Blob_Release(psb);
    ID3D10Blob_Release(sig);
    for (i = 0; i < NBUF; i++) {
        ID3D12CommandAllocator_Release(alloc[i]);
        ID3D12Resource_Release(bbuf[i]);
    }
    ID3D12Fence_Release(fence);
    CloseHandle(fence_ev);
    ID3D12DescriptorHeap_Release(rtv_heap);
    IDXGISwapChain3_Release(sc);
    ID3D12CommandQueue_Release(queue);
    IDXGIFactory4_Release(factory);
    ID3D12Device_Release(dev);
    DestroyWindow(hwnd);
    return 0;
}
