/* audiotest.exe / audiotest32.exe: a WASAPI shared-mode tone (WP-1.7).
 *
 *   audiotest.exe [--seconds N] [--hz F] [--volume P] [--buffer-ms M]
 *                 [--max-underruns K] [--timeout S]
 *
 * Opens the default render endpoint in shared, event-driven mode, plays a sine
 * tone (default 440 Hz at 10 % of full scale, 60 s) in the mix format, and
 * reports what a game's audio thread would see:
 *   audio_device, mix_format, buffer_frames, default_period_ms, min_period_ms,
 *   stream_latency_ms (IAudioClient::GetStreamLatency), latency_ms (stream
 *   latency plus one buffer: the delay from writing a frame to hearing it),
 *   frames_written, played_ms (from IAudioClock), underruns, max_late_ms,
 *   then `PASS audio` or `FAIL audio <reason>`.
 *
 * An underrun is a wakeup that finds the endpoint buffer empty
 * (GetCurrentPadding() == 0) after the first fill, or an AUDCLNT_BUFFERFLAGS
 * glitch the clock reports as a discontinuity. PASS needs the stream to have
 * played at least 95 % of the requested time and, with --max-underruns K, at
 * most K underruns (by default underruns are only counted).
 *
 * Exit codes: 0 PASS, 1 FAIL, 2 bad arguments, 3 watchdog.
 */
#define COBJMACROS
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <initguid.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <mmreg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include "sysinfo.h"

#define REFTIMES_PER_MS 10000LL

/* KSDATAFORMAT_SUBTYPE_IEEE_FLOAT (ksmedia.h declares it without a definition here). */
static const GUID subtype_float = { 0x00000003, 0x0000, 0x0010, { 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71 } };

static int opt_seconds = 60, opt_max_underruns = -1, opt_timeout = -1, opt_buffer_ms = 40;
static double opt_hz = 440.0, opt_volume = 0.10;
static HANDLE g_done;

static void kv(const char *key, const char *fmt, ...) __attribute__((format(gnu_printf, 2, 3)));
static void kv(const char *key, const char *fmt, ...)
{
    va_list ap;
    printf("%s=", key);
    va_start(ap, fmt);
    vprintf(fmt, ap);
    va_end(ap);
    putchar('\n');
    fflush(stdout);
}

static void fail(const char *fmt, ...) __attribute__((format(gnu_printf, 1, 2), noreturn));
static void fail(const char *fmt, ...)
{
    char buf[1024], *p;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    for (p = buf; *p; p++)
        if (*p == '\r' || *p == '\n') *p = ' ';
    printf("FAIL audio %s\n", buf);
    fflush(stdout);
    ExitProcess(1);
}

static DWORD WINAPI watchdog(void *arg)
{
    (void)arg;
    if (WaitForSingleObject(g_done, (DWORD)opt_timeout * 1000u) == WAIT_TIMEOUT) {
        printf("FAIL audio timeout: no result after %d s (hung?)\n", opt_timeout);
        fflush(stdout);
        TerminateProcess(GetCurrentProcess(), 3);
        return 0;
    }
    Sleep(10000);
    printf("WARN audio hung during shutdown; terminated\n");
    fflush(stdout);
    TerminateProcess(GetCurrentProcess(), 4);
    return 0;
}

static int arg_num(int argc, char **argv, int *i, const char *name, double *out)
{
    size_t n = strlen(name);
    const char *a = argv[*i], *v;
    char *e;
    if (strncmp(a, name, n) != 0) return 0;
    if (a[n] == '=') v = a + n + 1;
    else if (a[n] == 0 && *i + 1 < argc) v = argv[++*i];
    else return -1;
    *out = strtod(v, &e);
    return *e ? -1 : 1;
}

static void usage(void)
{
    printf("usage: audiotest.exe [--seconds N] [--hz F] [--volume P] [--buffer-ms M] [--max-underruns K] [--timeout S]\n");
}

/* Is the mix format IEEE float (else 16-bit PCM is assumed and checked)? */
static int is_float(const WAVEFORMATEX *wf)
{
    if (wf->wFormatTag == WAVE_FORMAT_IEEE_FLOAT) return 1;
    if (wf->wFormatTag == WAVE_FORMAT_EXTENSIBLE) {
        const WAVEFORMATEXTENSIBLE *x = (const WAVEFORMATEXTENSIBLE *)wf;
        return IsEqualGUID(&x->SubFormat, &subtype_float);
    }
    return 0;
}

static void fill(BYTE *dst, UINT32 frames, const WAVEFORMATEX *wf, double *phase)
{
    const double step = 2.0 * 3.14159265358979323846 * opt_hz / (double)wf->nSamplesPerSec;
    UINT32 f;
    WORD c;
    for (f = 0; f < frames; f++) {
        double v = sin(*phase) * opt_volume;
        *phase += step;
        if (*phase > 2.0 * 3.14159265358979323846) *phase -= 2.0 * 3.14159265358979323846;
        for (c = 0; c < wf->nChannels; c++) {
            if (is_float(wf)) {
                ((float *)dst)[f * wf->nChannels + c] = (float)v;
            } else {
                ((INT16 *)dst)[f * wf->nChannels + c] = (INT16)(v * 32767.0);
            }
        }
    }
}

int main(int argc, char **argv)
{
    IMMDeviceEnumerator *en = NULL;
    IMMDevice *devp = NULL;
    IAudioClient *ac = NULL;
    IAudioRenderClient *rc = NULL;
    IAudioClock *clock = NULL;
    WAVEFORMATEX *wf = NULL;
    REFERENCE_TIME def_period = 0, min_period = 0, latency = 0;
    UINT32 buf_frames = 0, pad;
    UINT64 written = 0, clk_freq = 0, clk_pos = 0, clk_qpc = 0;
    LPWSTR id = NULL;
    HANDLE ev, th;
    HRESULT hr;
    BYTE *data;
    double phase = 0, max_late_ms = 0, played_ms;
    LARGE_INTEGER qf, t0, now, last_wake;
    int i, underruns = 0, wakeups = 0;

    setvbuf(stdout, NULL, _IOLBF, 4096);
    for (i = 1; i < argc; i++) {
        double v;
        int r;
        if (!strcmp(argv[i], "--help") || !strcmp(argv[i], "-h")) { usage(); return 0; }
        if ((r = arg_num(argc, argv, &i, "--seconds", &v)) > 0 && v >= 1) { opt_seconds = (int)v; continue; }
        if (r < 0) goto bad;
        if ((r = arg_num(argc, argv, &i, "--hz", &v)) > 0 && v > 20 && v < 20000) { opt_hz = v; continue; }
        if (r < 0) goto bad;
        if ((r = arg_num(argc, argv, &i, "--volume", &v)) > 0 && v >= 0 && v <= 100) { opt_volume = v / 100.0; continue; }
        if (r < 0) goto bad;
        if ((r = arg_num(argc, argv, &i, "--buffer-ms", &v)) > 0 && v >= 3 && v <= 500) { opt_buffer_ms = (int)v; continue; }
        if (r < 0) goto bad;
        if ((r = arg_num(argc, argv, &i, "--max-underruns", &v)) > 0 && v >= 0) { opt_max_underruns = (int)v; continue; }
        if (r < 0) goto bad;
        if ((r = arg_num(argc, argv, &i, "--timeout", &v)) > 0 && v >= 0) { opt_timeout = (int)v; continue; }
    bad:
        usage();
        printf("FAIL audio bad-args '%s'\n", argv[i]);
        return 2;
    }
    if (opt_timeout < 0) opt_timeout = opt_seconds + 30;

    kv("program", "audiotest.exe");
    kv("pointer_size", "%u", (unsigned)sizeof(void *));
    sysinfo_print();
    kv("seconds", "%d", opt_seconds);
    kv("tone_hz", "%.1f", opt_hz);
    kv("volume_percent", "%.0f", opt_volume * 100.0);

    g_done = CreateEventA(NULL, TRUE, FALSE, NULL);
    if (opt_timeout > 0 && (th = CreateThread(NULL, 0, watchdog, NULL, 0, NULL))) CloseHandle(th);

    hr = CoInitializeEx(NULL, COINIT_MULTITHREADED);
    if (FAILED(hr)) fail("CoInitializeEx hr=0x%08lx", (unsigned long)hr);
    hr = CoCreateInstance(&CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL, &IID_IMMDeviceEnumerator, (void **)&en);
    if (FAILED(hr)) fail("CoCreateInstance(MMDeviceEnumerator) hr=0x%08lx", (unsigned long)hr);
    hr = IMMDeviceEnumerator_GetDefaultAudioEndpoint(en, eRender, eConsole, &devp);
    if (FAILED(hr)) fail("GetDefaultAudioEndpoint(eRender) hr=0x%08lx (no output device?)", (unsigned long)hr);
    if (SUCCEEDED(IMMDevice_GetId(devp, &id)) && id) {
        char buf[512];
        WideCharToMultiByte(CP_UTF8, 0, id, -1, buf, sizeof buf, NULL, NULL);
        kv("audio_device", "%s", buf);
        CoTaskMemFree(id);
    }
    hr = IMMDevice_Activate(devp, &IID_IAudioClient, CLSCTX_ALL, NULL, (void **)&ac);
    if (FAILED(hr)) fail("IMMDevice::Activate(IAudioClient) hr=0x%08lx", (unsigned long)hr);
    hr = IAudioClient_GetMixFormat(ac, &wf);
    if (FAILED(hr)) fail("GetMixFormat hr=0x%08lx", (unsigned long)hr);
    kv("mix_format", "%luHz %uch %ubit %s", (unsigned long)wf->nSamplesPerSec, wf->nChannels, wf->wBitsPerSample,
       is_float(wf) ? "float" : "pcm");
    if (!is_float(wf) && wf->wBitsPerSample != 16) fail("unsupported mix format: %u-bit integer", wf->wBitsPerSample);
    hr = IAudioClient_GetDevicePeriod(ac, &def_period, &min_period);
    if (SUCCEEDED(hr)) {
        kv("default_period_ms", "%.2f", (double)def_period / REFTIMES_PER_MS);
        kv("min_period_ms", "%.2f", (double)min_period / REFTIMES_PER_MS);
    }
    hr = IAudioClient_Initialize(ac, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                                 (REFERENCE_TIME)opt_buffer_ms * REFTIMES_PER_MS, 0, wf, NULL);
    if (FAILED(hr)) fail("IAudioClient::Initialize(shared, event, %d ms) hr=0x%08lx", opt_buffer_ms, (unsigned long)hr);
    ev = CreateEventA(NULL, FALSE, FALSE, NULL);
    hr = IAudioClient_SetEventHandle(ac, ev);
    if (FAILED(hr)) fail("SetEventHandle hr=0x%08lx", (unsigned long)hr);
    hr = IAudioClient_GetBufferSize(ac, &buf_frames);
    if (FAILED(hr)) fail("GetBufferSize hr=0x%08lx", (unsigned long)hr);
    kv("buffer_frames", "%u", buf_frames);
    kv("buffer_ms", "%.2f", 1000.0 * buf_frames / wf->nSamplesPerSec);
    if (SUCCEEDED(IAudioClient_GetStreamLatency(ac, &latency)))
        kv("stream_latency_ms", "%.2f", (double)latency / REFTIMES_PER_MS);
    kv("latency_ms", "%.2f", (double)latency / REFTIMES_PER_MS + 1000.0 * buf_frames / wf->nSamplesPerSec);
    hr = IAudioClient_GetService(ac, &IID_IAudioRenderClient, (void **)&rc);
    if (FAILED(hr)) fail("GetService(IAudioRenderClient) hr=0x%08lx", (unsigned long)hr);
    if (FAILED(IAudioClient_GetService(ac, &IID_IAudioClock, (void **)&clock))) clock = NULL;
    if (clock) IAudioClock_GetFrequency(clock, &clk_freq);

    /* Prime the whole buffer, then start. */
    hr = IAudioRenderClient_GetBuffer(rc, buf_frames, &data);
    if (FAILED(hr)) fail("GetBuffer(prime) hr=0x%08lx", (unsigned long)hr);
    fill(data, buf_frames, wf, &phase);
    IAudioRenderClient_ReleaseBuffer(rc, buf_frames, 0);
    written += buf_frames;
    hr = IAudioClient_Start(ac);
    if (FAILED(hr)) fail("IAudioClient::Start hr=0x%08lx", (unsigned long)hr);
    QueryPerformanceFrequency(&qf);
    QueryPerformanceCounter(&t0);
    last_wake = t0;

    for (;;) {
        double late_ms;
        UINT32 avail;
        DWORD w = WaitForSingleObject(ev, 2000);
        QueryPerformanceCounter(&now);
        if ((double)(now.QuadPart - t0.QuadPart) / (double)qf.QuadPart >= opt_seconds) break;
        if (w != WAIT_OBJECT_0) fail("no buffer event for 2 s (stream stalled after %llu frames)",
                                     (unsigned long long)written);
        wakeups++;
        late_ms = 1000.0 * (double)(now.QuadPart - last_wake.QuadPart) / (double)qf.QuadPart;
        if (late_ms > max_late_ms) max_late_ms = late_ms;
        last_wake = now;
        hr = IAudioClient_GetCurrentPadding(ac, &pad);
        if (FAILED(hr)) fail("GetCurrentPadding hr=0x%08lx", (unsigned long)hr);
        if (pad == 0) underruns++;
        avail = buf_frames - pad;
        if (!avail) continue;
        hr = IAudioRenderClient_GetBuffer(rc, avail, &data);
        if (FAILED(hr)) fail("GetBuffer hr=0x%08lx", (unsigned long)hr);
        fill(data, avail, wf, &phase);
        IAudioRenderClient_ReleaseBuffer(rc, avail, 0);
        written += avail;
    }
    if (clock && clk_freq) {
        IAudioClock_GetPosition(clock, &clk_pos, &clk_qpc);
        played_ms = 1000.0 * (double)clk_pos / (double)clk_freq;
    } else {
        played_ms = 1000.0 * (double)written / wf->nSamplesPerSec;
    }
    IAudioClient_Stop(ac);

    kv("frames_written", "%llu", (unsigned long long)written);
    kv("wakeups", "%d", wakeups);
    kv("max_wakeup_gap_ms", "%.2f", max_late_ms);
    kv("played_ms", "%.0f", played_ms);
    kv("underruns", "%d", underruns);
    SetEvent(g_done);
    if (played_ms < 0.95 * 1000.0 * opt_seconds)
        fail("played %.0f ms of %d s (stream did not keep up)", played_ms, opt_seconds);
    if (opt_max_underruns >= 0 && underruns > opt_max_underruns)
        fail("%d underruns (allowed %d)", underruns, opt_max_underruns);
    printf("PASS audio\n");
    fflush(stdout);

    if (clock) IAudioClock_Release(clock);
    IAudioRenderClient_Release(rc);
    CoTaskMemFree(wf);
    IAudioClient_Release(ac);
    IMMDevice_Release(devp);
    IMMDeviceEnumerator_Release(en);
    CloseHandle(ev);
    CoUninitialize();
    return 0;
}
