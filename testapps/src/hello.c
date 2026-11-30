/* hello32.exe / hello64.exe: console sanity check.
 * Prints pointer size, Windows/Wine version, WoW64 state and CPU features
 * (as CPUID reports them and as Windows reports them), runs a tiny
 * SSE4.2/AVX/AVX2 self-test for each feature CPUID advertises, then
 * prints "PASS hello". Under Rosetta 2, AVX/AVX2 are only advertised when
 * ROSETTA_ADVERTISE_AVX=1 is set (macOS 15+). */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include <cpuid.h>
#include <immintrin.h>
#include "sysinfo.h"

#ifndef PF_SSSE3_INSTRUCTIONS_AVAILABLE
#define PF_SSSE3_INSTRUCTIONS_AVAILABLE 36
#endif
#ifndef PF_SSE4_1_INSTRUCTIONS_AVAILABLE
#define PF_SSE4_1_INSTRUCTIONS_AVAILABLE 37
#endif
#ifndef PF_SSE4_2_INSTRUCTIONS_AVAILABLE
#define PF_SSE4_2_INSTRUCTIONS_AVAILABLE 38
#endif
#ifndef PF_AVX_INSTRUCTIONS_AVAILABLE
#define PF_AVX_INSTRUCTIONS_AVAILABLE 39
#endif
#ifndef PF_AVX2_INSTRUCTIONS_AVAILABLE
#define PF_AVX2_INSTRUCTIONS_AVAILABLE 40
#endif
#ifndef PF_AVX512F_INSTRUCTIONS_AVAILABLE
#define PF_AVX512F_INSTRUCTIONS_AVAILABLE 41
#endif

static unsigned long long xgetbv0(void)
{
    unsigned int a, d;
    __asm__ volatile("xgetbv" : "=a"(a), "=d"(d) : "c"(0));
    return ((unsigned long long)d << 32) | a;
}

__attribute__((target("sse4.2"), noinline)) static int test_sse42(void)
{
    /* CRC32C via the SSE4.2 instruction vs a bitwise software reference. */
    unsigned int v = 0x12345678u, hw = _mm_crc32_u32(0, v), sw = 0;
    int i, b;
    for (i = 0; i < 4; i++) {
        sw ^= (v >> (8 * i)) & 0xff;
        for (b = 0; b < 8; b++) sw = (sw >> 1) ^ (0x82F63B78u & (0u - (sw & 1u)));
    }
    return hw == sw;
}

__attribute__((target("avx"), noinline)) static int test_avx(void)
{
    float a[8] = { 1, 2, 3, 4, 5, 6, 7, 8 }, b[8] = { 8, 7, 6, 5, 4, 3, 2, 1 }, c[8];
    int i;
    __m256 r = _mm256_add_ps(_mm256_loadu_ps(a), _mm256_loadu_ps(b));
    _mm256_storeu_ps(c, r);
    for (i = 0; i < 8; i++) if (c[i] != 9.0f) return 0;
    return 1;
}

__attribute__((target("avx2"), noinline)) static int test_avx2(void)
{
    int a[8] = { 1, 2, 3, 4, 5, 6, 7, 8 }, b[8] = { 8, 7, 6, 5, 4, 3, 2, 1 }, c[8];
    int i;
    __m256i r = _mm256_add_epi32(_mm256_loadu_si256((const __m256i *)a), _mm256_loadu_si256((const __m256i *)b));
    _mm256_storeu_si256((__m256i *)c, r);
    for (i = 0; i < 8; i++) if (c[i] != 9) return 0;
    return 1;
}

static const char *machine_name(USHORT m)
{
    switch (m) {
    case 0: return "none";
    case IMAGE_FILE_MACHINE_I386: return "x86";
    case IMAGE_FILE_MACHINE_AMD64: return "x86_64";
    case 0xAA64: return "arm64";
    case IMAGE_FILE_MACHINE_ARMNT: return "arm";
    default: return "other";
    }
}

int main(int argc, char **argv)
{
    unsigned int a, b, c, d, max_leaf, max_ext;
    unsigned int f1c = 0, f1d = 0, f7b = 0, f7c = 0, e1c = 0;
    char vendor[13] = { 0 }, brand[49] = { 0 };
    unsigned long long xcr0 = 0;
    int osxsave, os_avx, os_avx512, has_avx, has_avx2, has_sse42, has_avx512f;
    SYSTEM_INFO si;
    MEMORYSTATUSEX ms;
    char exe[MAX_PATH];
    (void)argc; (void)argv;

    setvbuf(stdout, NULL, _IOLBF, 4096);
    GetModuleFileNameA(NULL, exe, sizeof exe);
    printf("program=%s\n", exe);
#if defined(_WIN64)
    printf("arch=x86_64\n");
#else
    printf("arch=x86\n");
#endif
    printf("pointer_size=%u\n", (unsigned)sizeof(void *));
    sysinfo_print();

    {
        typedef BOOL (WINAPI *IsWow64Process2_fn)(HANDLE, USHORT *, USHORT *);
        typedef BOOL (WINAPI *IsWow64Process_fn)(HANDLE, PBOOL);
        HMODULE k = GetModuleHandleA("kernel32.dll");
        IsWow64Process2_fn w2 = (IsWow64Process2_fn)(void *)GetProcAddress(k, "IsWow64Process2");
        IsWow64Process_fn w1 = (IsWow64Process_fn)(void *)GetProcAddress(k, "IsWow64Process");
        USHORT pm = 0, nm = 0;
        BOOL wow = FALSE;
        if (w2 && w2(GetCurrentProcess(), &pm, &nm))
            printf("wow64=%d\nprocess_machine=%s\nnative_machine=%s\n", pm != 0, machine_name(pm), machine_name(nm));
        else if (w1 && w1(GetCurrentProcess(), &wow))
            printf("wow64=%d\n", wow ? 1 : 0);
    }

    GetNativeSystemInfo(&si);
    printf("cpu_count=%lu\npage_size=%lu\n", si.dwNumberOfProcessors, si.dwPageSize);
    ms.dwLength = sizeof ms;
    if (GlobalMemoryStatusEx(&ms))
        printf("memory_total_mb=%llu\n", (unsigned long long)(ms.ullTotalPhys >> 20));

    max_leaf = __get_cpuid_max(0, NULL);
    __cpuid(0, a, b, c, d);
    memcpy(vendor + 0, &b, 4);
    memcpy(vendor + 4, &d, 4);
    memcpy(vendor + 8, &c, 4);
    max_ext = __get_cpuid_max(0x80000000u, NULL);
    if (max_ext >= 0x80000004u) {
        unsigned int *p = (unsigned int *)brand;
        __cpuid(0x80000002u, p[0], p[1], p[2], p[3]);
        __cpuid(0x80000003u, p[4], p[5], p[6], p[7]);
        __cpuid(0x80000004u, p[8], p[9], p[10], p[11]);
    }
    if (max_leaf >= 1) __cpuid(1, a, b, f1c, f1d);
    if (max_leaf >= 7) __cpuid_count(7, 0, a, f7b, f7c, d);
    if (max_ext >= 0x80000001u) __cpuid(0x80000001u, a, b, e1c, d);

    {
        const char *br = brand;
        while (*br == ' ') br++;
        printf("cpu_vendor=%s\ncpu_brand=%s\n", vendor, br);
    }

    osxsave = (f1c & bit_OSXSAVE) != 0;
    if (osxsave) xcr0 = xgetbv0();
    os_avx = osxsave && (xcr0 & 0x6) == 0x6;
    os_avx512 = os_avx && (xcr0 & 0xe0) == 0xe0;
    has_sse42 = (f1c & bit_SSE4_2) != 0;
    has_avx = (f1c & bit_AVX) && os_avx;
    has_avx2 = has_avx && (f7b & bit_AVX2);
    has_avx512f = os_avx512 && (f7b & bit_AVX512F);

    printf("cpuid_sse2=%d\n", (f1d & bit_SSE2) != 0);
    printf("cpuid_sse3=%d\n", (f1c & bit_SSE3) != 0);
    printf("cpuid_ssse3=%d\n", (f1c & bit_SSSE3) != 0);
    printf("cpuid_sse4_1=%d\n", (f1c & bit_SSE4_1) != 0);
    printf("cpuid_sse4_2=%d\n", has_sse42);
    printf("cpuid_popcnt=%d\n", (f1c & bit_POPCNT) != 0);
    printf("cpuid_aes=%d\n", (f1c & bit_AES) != 0);
    printf("cpuid_osxsave=%d\n", osxsave);
    printf("xcr0=0x%llx\n", xcr0);
    printf("cpuid_avx=%d\n", (f1c & bit_AVX) != 0);
    printf("cpuid_f16c=%d\n", (f1c & bit_F16C) != 0);
    printf("cpuid_fma=%d\n", (f1c & bit_FMA) != 0);
    printf("cpuid_avx2=%d\n", (f7b & bit_AVX2) != 0);
    printf("cpuid_bmi1=%d\n", (f7b & bit_BMI) != 0);
    printf("cpuid_bmi2=%d\n", (f7b & bit_BMI2) != 0);
    printf("cpuid_avx512f=%d\n", (f7b & bit_AVX512F) != 0);
    printf("cpuid_lzcnt=%d\n", (e1c & bit_LZCNT) != 0);
    printf("os_avx_enabled=%d\n", os_avx);
    printf("usable_sse4_2=%d\nusable_avx=%d\nusable_avx2=%d\nusable_avx512f=%d\n",
           has_sse42, has_avx, has_avx2, has_avx512f);

    printf("pf_sse3=%d\n", IsProcessorFeaturePresent(PF_SSE3_INSTRUCTIONS_AVAILABLE) ? 1 : 0);
    printf("pf_ssse3=%d\n", IsProcessorFeaturePresent(PF_SSSE3_INSTRUCTIONS_AVAILABLE) ? 1 : 0);
    printf("pf_sse4_1=%d\n", IsProcessorFeaturePresent(PF_SSE4_1_INSTRUCTIONS_AVAILABLE) ? 1 : 0);
    printf("pf_sse4_2=%d\n", IsProcessorFeaturePresent(PF_SSE4_2_INSTRUCTIONS_AVAILABLE) ? 1 : 0);
    printf("pf_avx=%d\n", IsProcessorFeaturePresent(PF_AVX_INSTRUCTIONS_AVAILABLE) ? 1 : 0);
    printf("pf_avx2=%d\n", IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE) ? 1 : 0);
    printf("pf_avx512f=%d\n", IsProcessorFeaturePresent(PF_AVX512F_INSTRUCTIONS_AVAILABLE) ? 1 : 0);

    /* Timer quality: games pace frames with QPC and Sleep(1). */
    {
        LARGE_INTEGER f, a0, a1, b0, b1;
        long long min_delta = -1;
        int k;
        QueryPerformanceFrequency(&f);
        for (k = 0; k < 200000; k++) {
            QueryPerformanceCounter(&a0);
            do QueryPerformanceCounter(&a1); while (a1.QuadPart == a0.QuadPart);
            if (min_delta < 0 || a1.QuadPart - a0.QuadPart < min_delta) min_delta = a1.QuadPart - a0.QuadPart;
            if (k > 1000 && min_delta <= 1) break;
        }
        printf("qpc_frequency=%lld\n", (long long)f.QuadPart);
        printf("qpc_resolution_ns=%.1f\n", (double)min_delta * 1e9 / (double)f.QuadPart);
        QueryPerformanceCounter(&b0);
        for (k = 0; k < 20; k++) Sleep(1);
        QueryPerformanceCounter(&b1);
        printf("sleep1_avg_ms=%.3f\n", (double)(b1.QuadPart - b0.QuadPart) * 1000.0 / (double)f.QuadPart / 20.0);
    }

    if (has_sse42) printf("exec_sse4_2=%s\n", test_sse42() ? "ok" : "wrong-result");
    else printf("exec_sse4_2=skipped\n");
    if (has_avx) printf("exec_avx=%s\n", test_avx() ? "ok" : "wrong-result");
    else printf("exec_avx=skipped\n");
    if (has_avx2) printf("exec_avx2=%s\n", test_avx2() ? "ok" : "wrong-result");
    else printf("exec_avx2=skipped\n");

    printf("PASS hello\n");
    fflush(stdout);
    return 0;
}
