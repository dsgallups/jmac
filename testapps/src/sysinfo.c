#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <stdio.h>
#include "sysinfo.h"

typedef LONG (WINAPI *RtlGetVersion_fn)(PRTL_OSVERSIONINFOW);
typedef const char *(CDECL *wine_get_version_fn)(void);
typedef void (CDECL *wine_get_host_version_fn)(const char **sysname, const char **release);

const char *sysinfo_wine_version(void)
{
    HMODULE nt = GetModuleHandleA("ntdll.dll");
    wine_get_version_fn f = nt ? (wine_get_version_fn)(void *)GetProcAddress(nt, "wine_get_version") : NULL;
    return f ? f() : NULL;
}

void sysinfo_print(void) { sysinfo_print_prefixed(""); }

void sysinfo_print_prefixed(const char *p)
{
    HMODULE nt = GetModuleHandleA("ntdll.dll");
    RTL_OSVERSIONINFOEXW vi;
    RtlGetVersion_fn rgv;
    char buf[256];
    DWORD sz;

    ZeroMemory(&vi, sizeof vi);
    vi.dwOSVersionInfoSize = sizeof vi;
    rgv = nt ? (RtlGetVersion_fn)(void *)GetProcAddress(nt, "RtlGetVersion") : NULL;
    if (rgv && rgv((PRTL_OSVERSIONINFOW)&vi) == 0)
        printf("%sos_version=%lu.%lu.%lu\n", p, vi.dwMajorVersion, vi.dwMinorVersion, vi.dwBuildNumber);
    else
        printf("%sos_version=unknown\n", p);

    sz = sizeof buf;
    if (RegGetValueA(HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion",
                     "ProductName", RRF_RT_REG_SZ, NULL, buf, &sz) == ERROR_SUCCESS)
        printf("%sos_product=%s\n", p, buf);

    if (nt) {
        wine_get_version_fn gv = (wine_get_version_fn)(void *)GetProcAddress(nt, "wine_get_version");
        wine_get_version_fn gb = (wine_get_version_fn)(void *)GetProcAddress(nt, "wine_get_build_id");
        wine_get_host_version_fn gh = (wine_get_host_version_fn)(void *)GetProcAddress(nt, "wine_get_host_version");
        if (gv) {
            printf("%swine_version=%s\n", p, gv());
            if (gb) printf("%swine_build=%s\n", p, gb());
            if (gh) {
                const char *sys = NULL, *rel = NULL;
                gh(&sys, &rel);
                printf("%swine_host=%s %s\n", p, sys ? sys : "?", rel ? rel : "?");
            }
        } else {
            printf("%swine_version=none\n", p);
        }
    }
    fflush(stdout);
}
