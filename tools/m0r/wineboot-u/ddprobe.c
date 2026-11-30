/*
 * ddprobe.c: WP-0R.3 loader probe. Which ddraw.dll does a 32-bit process get?
 *
 * It loads ddraw.dll by name (normal search order, so syswow64 under WoW64) and never calls into
 * DirectDraw: nothing is created, nothing renders. Build (run.sh does this into $DEV/m0r/wineboot-u/bin):
 *   i686-w64-mingw32-gcc -O2 -std=gnu11 -Wall -Wextra -static -static-libgcc -s -o ddprobe32.exe ddprobe.c
 *
 * Output, one key=value per line:
 *   module=<path>        GetModuleFileNameA of the loaded ddraw.dll
 *   cnc_export=yes|no    DDIsWindowed is exported (cnc-ddraw has it; Wine's ddraw does not)
 *   builtin_stamp=yes|no "Wine builtin DLL" at offset 0x40 of the mapped image (Wine's builtin stamp)
 *   kind=cnc-ddraw|cnc-ddraw-marked|wine-builtin|other|not-loaded
 *   PASS probe | FAIL probe
 * Exit code: 0 when ddraw.dll loaded, 2 when it did not.
 */
#include <windows.h>
#include <stdio.h>
#include <string.h>

int main(void)
{
    char path[MAX_PATH] = {0};
    HMODULE h = LoadLibraryA("ddraw.dll");
    if (!h) {
        printf("kind=not-loaded\nerror=%lu\nFAIL probe\n", (unsigned long)GetLastError());
        fflush(stdout);
        return 2;
    }
    GetModuleFileNameA(h, path, sizeof path - 1);
    int cnc = GetProcAddress(h, "DDIsWindowed") != NULL;
    int stamp = memcmp((const unsigned char *)h + 0x40, "Wine builtin DLL", 16) == 0;
    const char *kind = cnc ? (stamp ? "cnc-ddraw-marked" : "cnc-ddraw") : (stamp ? "wine-builtin" : "other");
    printf("module=%s\ncnc_export=%s\nbuiltin_stamp=%s\nkind=%s\n", path, cnc ? "yes" : "no",
           stamp ? "yes" : "no", kind);
    fflush(stdout);
    FreeLibrary(h);
    printf("PASS probe\n");
    fflush(stdout);
    return 0;
}
