/* wtm-pe scan fixture: a PE that exercises every reader of the scan in one image.
 *
 * - imports ddraw.dll and carries IID_IDirect3D7 in .rdata  -> ddraw + d3d7
 * - delay-loads d3d9.dll (dlltool --output-delaylib)        -> delay import, d3d9
 * - names L"vulkan-1.dll" as a UTF-16 string                -> vulkan (data strings)
 * - has a `.bind` section                                   -> SteamStub
 * - embeds Unreal's branch string as UTF-16                 -> unreal5
 * - two icon groups and a VERSIONINFO (scanfix.rc)          -> icons, file version 5.3.2.0
 *
 * It is never run; it only has to link. Built by build.sh, checked in. */
#include <windows.h>
#include <stdio.h>

typedef struct IDirectDraw7 IDirectDraw7;
HRESULT WINAPI DirectDrawCreateEx(GUID *guid, void **dd, REFIID iid, IUnknown *outer);
void *WINAPI Direct3DCreate9(UINT sdk);

/* IID_IDirect3D7 {f5049e77-4861-11d2-a407-00a0c90629a8}. */
static const GUID iid_d3d7 = {0xf5049e77, 0x4861, 0x11d2, {0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8}};
static const wchar_t vulkan_name[] = L"vulkan-1.dll";
static const wchar_t ue_branch[] = L"++UE5+Release-5.3";
__attribute__((section(".bind"), used)) static const char bind_marker[32] = "wtm-pe steamstub fixture";

int main(int argc, char **argv)
{
    (void)argv;
    if (argc > 99) {
        void *dd = NULL;
        DirectDrawCreateEx(NULL, &dd, &iid_d3d7, NULL);
        Direct3DCreate9(32);
    }
    printf("%ls %ls %p %s\n", vulkan_name, ue_branch, (const void *)&iid_d3d7, bind_marker);
    return 0;
}
