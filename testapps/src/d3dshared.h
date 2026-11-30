/* Helpers shared by d3d11tri.c and d3d12tri.c: HLSL source, runtime shader
 * compilation through d3dcompiler_47.dll (loaded dynamically, so a missing
 * compiler is reported as a FAIL reason instead of a loader error), and
 * feature-level names. Include after common.h and the D3D headers. */
#ifndef WTM_D3DSHARED_H
#define WTM_D3DSHARED_H

#include <d3dcommon.h>
#include <string.h>

/* COLOR comes first so the pixel shader input signature (COLOR only) is a
 * prefix of the vertex shader output signature; this keeps the shaders valid
 * on 9_x feature levels where the PS may not read SV_Position. */
static const char tri_hlsl[] =
    "cbuffer Rot : register(b0) { float4 rot; };\n"
    "struct VSIn { float2 pos : POSITION; float3 col : COLOR; };\n"
    "struct VSOut { float4 col : COLOR; float4 pos : SV_Position; };\n"
    "VSOut vs_main(VSIn i) {\n"
    "  VSOut o;\n"
    "  float2 p = float2(i.pos.x * rot.x - i.pos.y * rot.y, i.pos.x * rot.y + i.pos.y * rot.x);\n"
    "  p.x *= rot.z;\n"
    "  o.pos = float4(p, 0.0, 1.0);\n"
    "  o.col = float4(i.col, 1.0);\n"
    "  return o;\n"
    "}\n"
    "float4 ps_main(float4 col : COLOR) : SV_Target { return col; }\n";

typedef HRESULT (WINAPI *tri_D3DCompile_fn)(LPCVOID, SIZE_T, LPCSTR, const D3D_SHADER_MACRO *,
                                             ID3DInclude *, LPCSTR, LPCSTR, UINT, UINT,
                                             ID3DBlob **, ID3DBlob **);

static tri_D3DCompile_fn tri_load_d3dcompile(void)
{
    static const char *names[] = { "d3dcompiler_47.dll", "d3dcompiler_46.dll", "d3dcompiler_43.dll" };
    unsigned i;
    for (i = 0; i < sizeof names / sizeof names[0]; i++) {
        HMODULE m = LoadLibraryA(names[i]);
        if (m) {
            tri_D3DCompile_fn f = (tri_D3DCompile_fn)(void *)GetProcAddress(m, "D3DCompile");
            if (f) { tri_kv("d3dcompiler", "%s", names[i]); return f; }
        }
    }
    tri_fail("no d3dcompiler_4x.dll with D3DCompile found (err %lu)", GetLastError());
}

static ID3DBlob *tri_compile(tri_D3DCompile_fn compile, const char *entry, const char *target)
{
    ID3DBlob *code = NULL, *err = NULL;
    HRESULT hr = compile(tri_hlsl, strlen(tri_hlsl), "tri.hlsl", NULL, NULL, entry, target,
                         0, 0, &code, &err);
    if (FAILED(hr) || !code)
        tri_fail("D3DCompile(%s, %s) failed hr=0x%08lx: %s", entry, target, (unsigned long)hr,
                 err ? (const char *)ID3D10Blob_GetBufferPointer(err) : "(no log)");
    if (err) ID3D10Blob_Release(err);
    return code;
}

static const char *tri_fl_name(D3D_FEATURE_LEVEL fl)
{
    switch ((int)fl) {
    case 0x9100: return "9_1";
    case 0x9200: return "9_2";
    case 0x9300: return "9_3";
    case 0xa000: return "10_0";
    case 0xa100: return "10_1";
    case 0xb000: return "11_0";
    case 0xb100: return "11_1";
    case 0xc000: return "12_0";
    case 0xc100: return "12_1";
    case 0xc200: return "12_2";
    default: return "unknown";
    }
}

#endif
