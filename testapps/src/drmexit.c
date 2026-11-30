/* drmexit.exe: a D3D11 "game" whose Steamworks start fails, as a Steamworks title started
 * outside a running Steam client does.
 *
 * Adopted by WP-4.4a from wp/4.1-self-healing-backends (crates/wtm-it/tests/select_support/
 * drmexit.c, WP-4.1's select_drm_signature_no_advance case), so the select_ cases and attended
 * row 48 run testapps/bin/drmexit.exe. x86_64 only.
 *
 * It links d3d11.dll (so the scan gives it the D3D11 row) and creates a D3D11 device first, so the
 * planned renderer really loads (feature_level= tells which one). Then it prints the lines
 * steam_api64.dll prints when SteamAPI_Init fails and exits 1 within a second: an early non-zero
 * exit that, without the DRM signature (catalog/signatures.toml), would be renderer-class
 * (ARCHITECTURE §10.5). It never opens a window and never prints PASS: the expected verdict is
 * the DRM signature.
 *
 *   --plain        print the failure without the `[S_API FAIL]` prefix and without the
 *                  `SteamAPI_Init failed` line: only `SteamAPI_Init() failed; ...` lines, the form
 *                  WP-4.2's signatures.toml task matches (contract-changes "WP-3.2" item 12)
 *   --delay-ms N   wait N ms after the device, before the failure lines (default 500)
 *
 * Keys: app=drmexit, ptr_bits, the sysinfo lines, feature_level=<maj>_<min> (or
 * `d3d11_device=failed hr=...`), style=sapi|plain, then the failure lines; exit code 1.
 * Bad arguments: `FAIL drmexit bad-args ...`, exit 2.
 */
#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#include <windows.h>
#include <d3d11.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "sysinfo.h"

int main(int argc, char **argv)
{
    int plain = 0;
    long delay_ms = 500;
    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        int ok = 0;
        if (!strcmp(a, "--plain")) {
            plain = 1;
            ok = 1;
        } else if (!strcmp(a, "--delay-ms") && i + 1 < argc) {
            char *e;
            const char *v = argv[++i];
            delay_ms = strtol(v, &e, 10);
            ok = *v && !*e && delay_ms >= 0 && delay_ms <= 60000;
        }
        if (!ok) {
            printf("FAIL drmexit bad-args '%s'\n", a);
            return 2;
        }
    }
    setvbuf(stdout, NULL, _IONBF, 0);
    printf("app=drmexit\n");
    printf("ptr_bits=%d\n", (int)(sizeof(void *) * 8));
    sysinfo_print();
    D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1,
                                  D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_9_3};
    ID3D11Device *dev = NULL;
    ID3D11DeviceContext *ctx = NULL;
    D3D_FEATURE_LEVEL got = 0;
    HRESULT hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, levels, 5, D3D11_SDK_VERSION, &dev,
                                   &got, &ctx);
    if (hr == E_INVALIDARG) /* no 11_1 runtime: retry without it */
        hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, levels + 1, 4, D3D11_SDK_VERSION,
                               &dev, &got, &ctx);
    if (FAILED(hr)) {
        printf("d3d11_device=failed hr=0x%08lx\n", (unsigned long)hr);
    } else {
        printf("feature_level=%u_%u\n", (unsigned)got >> 12, ((unsigned)got >> 8) & 0xf);
        ID3D11DeviceContext_Release(ctx);
        ID3D11Device_Release(dev);
    }
    printf("style=%s\n", plain ? "plain" : "sapi");
    Sleep((DWORD)delay_ms);
    if (plain) {
        printf("SteamAPI_Init() failed; SteamAPI_IsSteamRunning() failed.\n");
        printf("SteamAPI_Init() failed; unable to locate a running instance of Steam, or a local "
               "steamclient.dll.\n");
    } else {
        printf("[S_API FAIL] SteamAPI_Init() failed; SteamAPI_IsSteamRunning() failed.\n");
        printf("[S_API FAIL] SteamAPI_Init() failed; unable to locate a running instance of Steam, or a local "
               "steamclient.dll.\n");
        printf("SteamAPI_Init failed\n");
    }
    return 1;
}
