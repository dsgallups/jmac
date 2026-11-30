/* mfplay.exe: plays a tiny clip through Media Foundation and checks what was
 * decoded, the way a game's intro video or cutscene player would.
 *
 *   mfplay.exe [--clip PATH] [--mode reader|session|all] [--expect RGBW]
 *              [--timeout S] [--require-env NAME]...
 *
 * Modes (default `all` = reader, then session):
 *   reader   IMFSourceReader with video processing on: H.264/WMV -> RGB32 (NV12
 *            if no converter), AAC/WMA -> PCM. Every sample is pulled as fast as
 *            the decoders go. This is the Unity-style path.
 *   session  IMFMediaSession with a partial topology (source -> sample grabber
 *            sinks); the topology loader must find the decoders and converters
 *            itself, and the presentation clock plays the clip in real time.
 *            This is the Unreal WmfMedia-style path. Nothing is played aloud.
 *
 * What PASS means (per mode): the video decodes to the expected sequence of
 * solid colours (the clip is red, green, blue, white for 0.5 s each, so a
 * black or garbage cutscene fails), with >= 90% of the frames, and the audio
 * decodes to a 440 Hz tone (zero-crossing estimate within 10%) at a sane level
 * with >= 90% of the samples.
 *
 * Output: key=value lines, then exactly one verdict line, `PASS mf` (exit 0) or
 * `FAIL mf <mode>: <reason>` (exit 1). Exit 2 = bad arguments, 3 = watchdog.
 *
 * --require-env NAME (repeatable, WP-1.7): NAME must be set in this process's own
 * environment, else the run stops before COM or Media Foundation start, with
 * `FAIL mf not run: NAME is not set ...` (exit 1). The R7 canaries require
 * GST_REGISTRY: without it Wine's GStreamer would build its plugin registry under
 * $HOME/.cache (CCR-0R.2-1 item 3) and the verdict would not be R7's. Checking the
 * environment the process really got holds whichever layer sets it (the runtime's
 * base_env reaches the process through the prefix's PrefixEnv, not the plan's env).
 *
 * --clip takes a path, or a bare file name (`clip.wmv`) that is looked up next
 * to the exe and then in ..\media\ (testapps/bin and testapps/media). No window
 * is ever opened, so it is safe as an off-screen probe (the media pre-warm).
 * Moved from tools/m0r/testapps (WP-0R.2) by WP-1.7.
 */
#define COBJMACROS
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <mferror.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#include <math.h>
#include "sysinfo.h"

#define MAX_FRAMES 4096
#define HNS_PER_S 10000000.0

/* ---- output helpers -------------------------------------------------- */

static volatile const char *g_phase = "init";
static HANDLE g_done_event;
static int g_timeout_s = 60;
#define MAX_REQUIRED_ENV 8
static const wchar_t *g_required_env[MAX_REQUIRED_ENV];
static int g_n_required_env;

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

static DWORD WINAPI watchdog(void *arg)
{
    (void)arg;
    if (WaitForSingleObject(g_done_event, (DWORD)g_timeout_s * 1000u) == WAIT_TIMEOUT) {
        printf("FAIL mf timeout: no result after %d s (stuck in %s)\n", g_timeout_s, (const char *)g_phase);
        fflush(stdout);
        TerminateProcess(GetCurrentProcess(), 3);
        return 0;
    }
    Sleep(10000);   /* verdict printed; if teardown hangs, end anyway */
    printf("WARN mf hung during shutdown; terminated\n");
    fflush(stdout);
    TerminateProcess(GetCurrentProcess(), 4);
    return 0;
}

static const char *utf8(const WCHAR *w)
{
    static char buf[4][1024];
    static int idx;
    char *b = buf[idx++ & 3];
    if (!WideCharToMultiByte(CP_UTF8, 0, w, -1, b, sizeof buf[0], NULL, NULL)) strcpy(b, "?");
    return b;
}

/* MF subtypes are FOURCC / wave-format-tag GUIDs {xxxxxxxx-0000-0010-8000-00aa00389b71}. */
static const char *subtype_name(const GUID *g)
{
    static char buf[4][48];
    static int idx;
    char *b = buf[idx++ & 3];
    static const BYTE tail[8] = { 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71 };
    if (g->Data2 == 0 && g->Data3 == 0x10 && !memcmp(g->Data4, tail, 8)) {
        DWORD d = g->Data1;
        switch (d) {
        case 22: return "RGB32";
        case 21: return "ARGB32";
        case 20: return "RGB24";
        case 1: return "PCM";
        case 3: return "Float";
        case 0x55: return "MP3";
        case 0x160: return "WMAudioV1";
        case 0x161: return "WMAudioV8";
        case 0x162: return "WMAudioV9";
        case 0x1610: return "AAC";
        case 0x1600: return "ADTS";
        }
        if (d >= 0x10000) {
            snprintf(b, 48, "%c%c%c%c", (char)(d & 0xff), (char)((d >> 8) & 0xff),
                     (char)((d >> 16) & 0xff), (char)((d >> 24) & 0xff));
            return b;
        }
        snprintf(b, 48, "tag_0x%lx", (unsigned long)d);
        return b;
    }
    snprintf(b, 48, "{%08lx-%04x-%04x-...}", (unsigned long)g->Data1, g->Data2, g->Data3);
    return b;
}

/* ---- decoded-content statistics ---------------------------------------- */

typedef struct vstats {
    UINT32 width, height;
    LONG stride;            /* bytes per row of the first plane; <0 = bottom-up */
    int nv12;               /* 0 = RGB32 (B,G,R,X), 1 = NV12 */
    int frames, bad_size;
    char cls[MAX_FRAMES];   /* per-frame class: R G B W K (black) ? (other) */
    DWORD first_rgb[8];     /* mean colour of the first frames, for the log */
    LONGLONG last_ts;
    int ts_backwards;
} vstats;

typedef struct astats {
    UINT32 rate, channels, bits, block;
    int is_float;
    LONGLONG frames;
    double sumsq;
    LONGLONG crossings;
    int state;              /* -1 below -thr, +1 above +thr, 0 unknown */
    int samples;
} astats;

static char classify(int r, int g, int b)
{
    if (r > 170 && g > 170 && b > 170) return 'W';
    if (r < 50 && g < 50 && b < 50) return 'K';
    if (r > 140 && g < 100 && b < 100) return 'R';
    if (g > 140 && r < 100 && b < 100) return 'G';
    if (b > 140 && r < 100 && g < 100) return 'B';
    return '?';
}

static int clamp255(double v) { return v < 0 ? 0 : v > 255 ? 255 : (int)(v + 0.5); }

/* scan0 = first (top) row of plane 0; pitch may be negative. */
static void video_frame(vstats *v, const BYTE *scan0, LONG pitch, DWORD avail)
{
    double sr = 0, sg = 0, sb = 0;
    int n = 0, gx, gy;
    UINT32 w = v->width, h = v->height;
    LONG apitch = pitch < 0 ? -pitch : pitch;
    DWORD need = v->nv12 ? (DWORD)(apitch * h * 3 / 2) : (DWORD)(apitch * h);

    if (!w || !h || !scan0 || (avail && avail < need)) { v->bad_size++; goto count; }
    /* Average an 8x8 grid over the central 80% of the frame. */
    for (gy = 0; gy < 8; gy++) {
        for (gx = 0; gx < 8; gx++) {
            UINT32 x = w / 10 + (w * 8 / 10) * (UINT32)gx / 7;
            UINT32 y = h / 10 + (h * 8 / 10) * (UINT32)gy / 7;
            if (x >= w) x = w - 1;
            if (y >= h) y = h - 1;
            if (!v->nv12) {
                const BYTE *p = scan0 + (LONG_PTR)y * pitch + 4 * x;
                sb += p[0]; sg += p[1]; sr += p[2];
            } else {
                /* BT.601 limited range; the UV plane follows the Y plane. */
                const BYTE *yp = scan0 + (LONG_PTR)y * pitch + x;
                const BYTE *uv = scan0 + (LONG_PTR)h * pitch + (LONG_PTR)(y / 2) * pitch + (x & ~1u);
                double Y = 1.164 * (yp[0] - 16), U = uv[0] - 128.0, V = uv[1] - 128.0;
                sr += clamp255(Y + 1.596 * V);
                sg += clamp255(Y - 0.813 * V - 0.391 * U);
                sb += clamp255(Y + 2.018 * U);
            }
            n++;
        }
    }
count:
    if (v->frames < MAX_FRAMES) {
        int r = n ? (int)(sr / n) : 0, g = n ? (int)(sg / n) : 0, b = n ? (int)(sb / n) : 0;
        v->cls[v->frames] = n ? classify(r, g, b) : '?';
        if (v->frames < 8) v->first_rgb[v->frames] = ((DWORD)r << 16) | ((DWORD)g << 8) | (DWORD)b;
    }
    v->frames++;
}

static void video_ts(vstats *v, LONGLONG ts)
{
    if (v->frames > 1 && ts < v->last_ts) v->ts_backwards++;
    v->last_ts = ts;
}

static void audio_data(astats *a, const BYTE *data, DWORD len)
{
    DWORD i, n;
    const double thr = 0.01;
    if (!a->block) return;
    n = len / a->block;
    for (i = 0; i < n; i++) {
        double s;
        const BYTE *p = data + (size_t)i * a->block;   /* channel 0 */
        if (a->is_float) { float f; memcpy(&f, p, 4); s = f; }
        else if (a->bits == 16) { short x; memcpy(&x, p, 2); s = x / 32768.0; }
        else if (a->bits == 32) { int x; memcpy(&x, p, 4); s = x / 2147483648.0; }
        else s = 0;
        a->sumsq += s * s;
        if (s > thr) { if (a->state == -1) a->crossings++; a->state = 1; }
        else if (s < -thr) a->state = -1;
    }
    a->frames += n;
    a->samples++;
}

/* Compresses the per-frame classes into runs, drops transitional runs, and
 * writes "R15,G15,..." into runs and "RGB..." into seq. */
static void video_runs(const vstats *v, char *runs, size_t rl, char *seq, size_t sl)
{
    char rc[MAX_FRAMES];
    int rn[MAX_FRAMES], nruns = 0, i, n = v->frames < MAX_FRAMES ? v->frames : MAX_FRAMES;
    int m = 0;
    size_t ro = 0, so = 0;

    for (i = 0; i < n; i++) {
        if (nruns && rc[nruns - 1] == v->cls[i]) rn[nruns - 1]++;
        else { rc[nruns] = v->cls[i]; rn[nruns] = 1; nruns++; }
    }
    runs[0] = 0;
    for (i = 0; i < nruns && ro + 16 < rl; i++)
        ro += (size_t)snprintf(runs + ro, rl - ro, "%s%c%d", i ? "," : "", rc[i], rn[i]);
    /* Sequence: runs of >= 3 frames of a real colour, adjacent duplicates merged. */
    for (i = 0; i < nruns; i++) {
        if (rc[i] == '?' || rn[i] < 3) continue;
        if (m && seq[so - 1] == rc[i]) continue;
        if (so + 1 < sl) { seq[so++] = rc[i]; m++; }
    }
    seq[so] = 0;
}

/* Returns NULL when the decoded content matches, else a reason (static). */
static const char *verify(const char *mode, const vstats *v, const astats *a, LONGLONG duration_hns,
                          double fps, const char *expect, int has_audio)
{
    static char why[512];
    char runs[1024], seq[256], key[64];
    double dur_s = duration_hns > 0 ? duration_hns / HNS_PER_S : 0;
    int want_frames = (dur_s > 0 && fps > 0) ? (int)(dur_s * fps * 0.9) : 30;
    double secs, rms, hz;
    LONGLONG want_audio;

    video_runs(v, runs, sizeof runs, seq, sizeof seq);
    secs = a->rate ? (double)a->frames / a->rate : 0;
    rms = a->frames ? sqrt(a->sumsq / (double)a->frames) : 0;
    hz = secs > 0 ? a->crossings / secs : 0;
    want_audio = (dur_s > 0 && a->rate) ? (LONGLONG)(dur_s * a->rate * 0.9) : 1;

    /* Print every statistic first, then judge. */
    snprintf(key, sizeof key, "%s_video_frames", mode); kv(key, "%d", v->frames);
    snprintf(key, sizeof key, "%s_video_runs", mode); kv(key, "%s", runs);
    snprintf(key, sizeof key, "%s_video_sequence", mode); kv(key, "%s", seq);
    if (v->frames > 0) {
        snprintf(key, sizeof key, "%s_video_first_rgb", mode);
        kv(key, "0x%06lx", (unsigned long)v->first_rgb[0]);
    }
    if (v->bad_size) { snprintf(key, sizeof key, "%s_video_bad_size", mode); kv(key, "%d", v->bad_size); }
    if (v->ts_backwards) { snprintf(key, sizeof key, "%s_video_ts_backwards", mode); kv(key, "%d", v->ts_backwards); }
    if (has_audio) {
        snprintf(key, sizeof key, "%s_audio_frames", mode); kv(key, "%lld", (long long)a->frames);
        snprintf(key, sizeof key, "%s_audio_seconds", mode); kv(key, "%.3f", secs);
        snprintf(key, sizeof key, "%s_audio_rms", mode); kv(key, "%.4f", rms);
        snprintf(key, sizeof key, "%s_audio_hz", mode); kv(key, "%.1f", hz);
    }

    if (v->frames == 0) return "no video frames decoded";
    if (v->frames < want_frames) {
        snprintf(why, sizeof why, "only %d video frames decoded (want >= %d)", v->frames, want_frames);
        return why;
    }
    if (strcmp(seq, expect) != 0) {
        snprintf(why, sizeof why, "decoded colours %.32s (runs %.200s), want %.32s%s", seq[0] ? seq : "none", runs, expect,
                 strchr(seq, 'K') || !seq[0] ? " (black or garbage frames)" : "");
        return why;
    }
    if (!has_audio) return "no audio stream in the clip";
    if (a->frames == 0) return "no audio samples decoded";
    if (a->frames < want_audio) {
        snprintf(why, sizeof why, "only %lld audio frames decoded (want >= %lld)", (long long)a->frames,
                 (long long)want_audio);
        return why;
    }
    if (rms < 0.02 || rms > 0.7) { snprintf(why, sizeof why, "audio level rms=%.4f outside 0.02..0.7 (silence?)", rms); return why; }
    if (hz < 396 || hz > 484) { snprintf(why, sizeof why, "audio tone %.1f Hz, want 440 +-10%%", hz); return why; }
    return NULL;
}

/* ---- reader mode -------------------------------------------------------- */

static int set_reader_video(IMFSourceReader *r, DWORD idx, const GUID *sub)
{
    IMFMediaType *t = NULL;
    HRESULT hr = MFCreateMediaType(&t);
    if (FAILED(hr)) return 0;
    IMFMediaType_SetGUID(t, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    IMFMediaType_SetGUID(t, &MF_MT_SUBTYPE, sub);
    hr = IMFSourceReader_SetCurrentMediaType(r, idx, NULL, t);
    IMFMediaType_Release(t);
    if (FAILED(hr)) kv("reader_video_set_hr", "%s 0x%08lx", subtype_name(sub), (unsigned long)hr);
    return SUCCEEDED(hr);
}

static void read_video_type(IMFSourceReader *r, DWORD idx, vstats *v)
{
    IMFMediaType *t = NULL;
    UINT64 fs = 0;
    UINT32 stride = 0;
    GUID sub;
    if (FAILED(IMFSourceReader_GetCurrentMediaType(r, idx, &t))) return;
    if (SUCCEEDED(IMFMediaType_GetUINT64(t, &MF_MT_FRAME_SIZE, &fs))) {
        v->width = (UINT32)(fs >> 32);
        v->height = (UINT32)fs;
    }
    if (SUCCEEDED(IMFMediaType_GetGUID(t, &MF_MT_SUBTYPE, &sub))) v->nv12 = IsEqualGUID(&sub, &MFVideoFormat_NV12);
    if (SUCCEEDED(IMFMediaType_GetUINT32(t, &MF_MT_DEFAULT_STRIDE, &stride))) v->stride = (LONG)(INT32)stride;
    else v->stride = (LONG)(v->nv12 ? v->width : v->width * 4);
    IMFMediaType_Release(t);
}

static void read_audio_type(IMFMediaType *t, astats *a)
{
    GUID sub;
    IMFMediaType_GetUINT32(t, &MF_MT_AUDIO_SAMPLES_PER_SECOND, &a->rate);
    IMFMediaType_GetUINT32(t, &MF_MT_AUDIO_NUM_CHANNELS, &a->channels);
    IMFMediaType_GetUINT32(t, &MF_MT_AUDIO_BITS_PER_SAMPLE, &a->bits);
    IMFMediaType_GetUINT32(t, &MF_MT_AUDIO_BLOCK_ALIGNMENT, &a->block);
    if (SUCCEEDED(IMFMediaType_GetGUID(t, &MF_MT_SUBTYPE, &sub))) a->is_float = IsEqualGUID(&sub, &MFAudioFormat_Float);
    if (!a->block && a->channels && a->bits) a->block = a->channels * a->bits / 8;
}

static void describe_native(const char *key, IMFMediaType *t, int video)
{
    GUID sub = GUID_NULL;
    UINT64 v64 = 0;
    UINT32 a = 0, b = 0;
    IMFMediaType_GetGUID(t, &MF_MT_SUBTYPE, &sub);
    if (video) {
        UINT64 fr = 0;
        IMFMediaType_GetUINT64(t, &MF_MT_FRAME_SIZE, &v64);
        IMFMediaType_GetUINT64(t, &MF_MT_FRAME_RATE, &fr);
        kv(key, "%s %ux%u %u/%u", subtype_name(&sub), (unsigned)(v64 >> 32), (unsigned)(UINT32)v64,
           (unsigned)(fr >> 32), (unsigned)(UINT32)fr);
    } else {
        IMFMediaType_GetUINT32(t, &MF_MT_AUDIO_SAMPLES_PER_SECOND, &a);
        IMFMediaType_GetUINT32(t, &MF_MT_AUDIO_NUM_CHANNELS, &b);
        kv(key, "%s %uHz %uch", subtype_name(&sub), (unsigned)a, (unsigned)b);
    }
}

static double type_fps(IMFMediaType *t)
{
    UINT64 fr = 0;
    if (FAILED(IMFMediaType_GetUINT64(t, &MF_MT_FRAME_RATE, &fr)) || !(UINT32)fr) return 0;
    return (double)(fr >> 32) / (double)(UINT32)fr;
}

static void process_video_sample(IMFSample *s, vstats *v)
{
    IMFMediaBuffer *buf = NULL;
    IMF2DBuffer *b2 = NULL;
    BYTE *scan0 = NULL, *data = NULL;
    LONG pitch = 0;
    DWORD maxlen = 0, cur = 0;

    if (FAILED(IMFSample_ConvertToContiguousBuffer(s, &buf))) { video_frame(v, NULL, 0, 0); return; }
    if (SUCCEEDED(IMFMediaBuffer_QueryInterface(buf, &IID_IMF2DBuffer, (void **)&b2)) &&
        SUCCEEDED(IMF2DBuffer_Lock2D(b2, &scan0, &pitch))) {
        video_frame(v, scan0, pitch, 0);
        IMF2DBuffer_Unlock2D(b2);
    } else if (SUCCEEDED(IMFMediaBuffer_Lock(buf, &data, &maxlen, &cur))) {
        LONG st = v->stride ? v->stride : (LONG)(v->width * 4);
        scan0 = st < 0 ? data + (size_t)(-st) * (v->height - 1) : data;
        video_frame(v, scan0, st, cur);
        IMFMediaBuffer_Unlock(buf);
    } else {
        video_frame(v, NULL, 0, 0);
    }
    if (b2) IMF2DBuffer_Release(b2);
    IMFMediaBuffer_Release(buf);
}

static void process_audio_sample(IMFSample *s, astats *a)
{
    IMFMediaBuffer *buf = NULL;
    BYTE *data = NULL;
    DWORD maxlen = 0, cur = 0;
    if (FAILED(IMFSample_ConvertToContiguousBuffer(s, &buf))) return;
    if (SUCCEEDED(IMFMediaBuffer_Lock(buf, &data, &maxlen, &cur))) {
        audio_data(a, data, cur);
        IMFMediaBuffer_Unlock(buf);
    }
    IMFMediaBuffer_Release(buf);
}

static const char *run_reader(const WCHAR *clip, const char *expect)
{
    static char why[512];
    static vstats v;
    static astats a;
    IMFAttributes *attr = NULL;
    IMFSourceReader *r = NULL;
    IMFMediaType *t = NULL;
    PROPVARIANT pv;
    HRESULT hr;
    DWORD i, vidx = (DWORD)-1, aidx = (DWORD)-1;
    LONGLONG duration = 0;
    double fps = 0;
    int veos = 0, aeos = 0, iter = 0;
    ULONGLONG t0;
    const char *res;

    memset(&v, 0, sizeof v);
    memset(&a, 0, sizeof a);
    g_phase = "reader: create";
    MFCreateAttributes(&attr, 2);
    IMFAttributes_SetUINT32(attr, &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, TRUE);
    t0 = GetTickCount64();
    hr = MFCreateSourceReaderFromURL(clip, attr, &r);
    IMFAttributes_Release(attr);
    kv("reader_create_ms", "%llu", (unsigned long long)(GetTickCount64() - t0));
    if (FAILED(hr) || !r) {
        snprintf(why, sizeof why, "MFCreateSourceReaderFromURL failed hr=0x%08lx (no media source for the container?)",
                 (unsigned long)hr);
        return why;
    }
    PropVariantInit(&pv);
    if (SUCCEEDED(IMFSourceReader_GetPresentationAttribute(r, MF_SOURCE_READER_MEDIASOURCE, &MF_PD_DURATION, &pv))) {
        duration = (LONGLONG)pv.uhVal.QuadPart;
        PropVariantClear(&pv);
    }
    kv("reader_duration_s", "%.3f", duration / HNS_PER_S);

    for (i = 0; i < 16; i++) {
        GUID major;
        hr = IMFSourceReader_GetNativeMediaType(r, i, 0, &t);
        if (hr == MF_E_INVALIDSTREAMNUMBER) break;
        if (FAILED(hr)) continue;
        if (SUCCEEDED(IMFMediaType_GetGUID(t, &MF_MT_MAJOR_TYPE, &major))) {
            if (IsEqualGUID(&major, &MFMediaType_Video) && vidx == (DWORD)-1) {
                vidx = i;
                describe_native("reader_video_native", t, 1);
                fps = type_fps(t);
            } else if (IsEqualGUID(&major, &MFMediaType_Audio) && aidx == (DWORD)-1) {
                aidx = i;
                describe_native("reader_audio_native", t, 0);
            }
        }
        IMFMediaType_Release(t);
        t = NULL;
    }
    kv("reader_streams", "%lu", (unsigned long)i);
    if (vidx == (DWORD)-1) { IMFSourceReader_Release(r); return "no video stream found by the media source"; }
    IMFSourceReader_SetStreamSelection(r, MF_SOURCE_READER_ALL_STREAMS, FALSE);
    IMFSourceReader_SetStreamSelection(r, vidx, TRUE);
    if (aidx != (DWORD)-1) IMFSourceReader_SetStreamSelection(r, aidx, TRUE);

    g_phase = "reader: set output types";
    t0 = GetTickCount64();
    if (set_reader_video(r, vidx, &MFVideoFormat_RGB32)) kv("reader_video_output", "RGB32");
    else if (set_reader_video(r, vidx, &MFVideoFormat_NV12)) kv("reader_video_output", "NV12 (no RGB32 converter)");
    else {
        IMFSourceReader_Release(r);
        return "no video decoder: neither RGB32 nor NV12 output could be set (see reader_video_set_hr)";
    }
    read_video_type(r, vidx, &v);
    kv("reader_video_frame", "%ux%u stride=%ld", (unsigned)v.width, (unsigned)v.height, (long)v.stride);

    if (aidx != (DWORD)-1) {
        MFCreateMediaType(&t);
        IMFMediaType_SetGUID(t, &MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        IMFMediaType_SetGUID(t, &MF_MT_SUBTYPE, &MFAudioFormat_PCM);
        IMFMediaType_SetUINT32(t, &MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        hr = IMFSourceReader_SetCurrentMediaType(r, aidx, NULL, t);
        IMFMediaType_Release(t);
        t = NULL;
        if (FAILED(hr)) {
            IMFSourceReader_Release(r);
            snprintf(why, sizeof why, "no audio decoder: PCM output could not be set hr=0x%08lx", (unsigned long)hr);
            return why;
        }
        if (SUCCEEDED(IMFSourceReader_GetCurrentMediaType(r, aidx, &t))) {
            read_audio_type(t, &a);
            IMFMediaType_Release(t);
            t = NULL;
        }
        kv("reader_audio_output", "%s %uHz %uch %ubit", a.is_float ? "Float" : "PCM", (unsigned)a.rate,
           (unsigned)a.channels, (unsigned)a.bits);
    } else {
        aeos = 1;
    }

    kv("reader_types_ms", "%llu", (unsigned long long)(GetTickCount64() - t0));
    g_phase = "reader: decode";
    t0 = GetTickCount64();
    while ((!veos || !aeos) && iter++ < 100000) {
        DWORD actual = 0, flags = 0;
        LONGLONG ts = 0;
        IMFSample *s = NULL;
        hr = IMFSourceReader_ReadSample(r, MF_SOURCE_READER_ANY_STREAM, 0, &actual, &flags, &ts, &s);
        if (FAILED(hr)) {
            snprintf(why, sizeof why, "ReadSample failed hr=0x%08lx after %d video frames", (unsigned long)hr, v.frames);
            if (s) IMFSample_Release(s);
            IMFSourceReader_Release(r);
            return why;
        }
        if (flags & MF_SOURCE_READERF_ERROR) {
            snprintf(why, sizeof why, "ReadSample reported a stream error on stream %lu", (unsigned long)actual);
            if (s) IMFSample_Release(s);
            IMFSourceReader_Release(r);
            return why;
        }
        if ((flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) && actual == vidx) read_video_type(r, vidx, &v);
        if (s) {
            if (actual == vidx) { video_ts(&v, ts); process_video_sample(s, &v); }
            else if (actual == aidx) process_audio_sample(s, &a);
            IMFSample_Release(s);
        }
        if (flags & MF_SOURCE_READERF_ENDOFSTREAM) {
            if (actual == vidx) veos = 1;
            else if (actual == aidx) aeos = 1;
        }
    }
    kv("reader_decode_ms", "%llu", (unsigned long long)(GetTickCount64() - t0));
    IMFSourceReader_Release(r);
    if (!veos || !aeos) return "reader never reached end of stream";
    res = verify("reader", &v, &a, duration, fps, expect, aidx != (DWORD)-1);
    return res;
}

/* ---- session mode --------------------------------------------------------- */

typedef struct grabber {
    IMFSampleGrabberSinkCallback iface;
    LONG ref;
    int video;
    vstats *v;
    astats *a;
    volatile LONG samples;
} grabber;

static grabber *impl(IMFSampleGrabberSinkCallback *i) { return (grabber *)i; }

static HRESULT STDMETHODCALLTYPE gb_qi(IMFSampleGrabberSinkCallback *This, REFIID riid, void **out)
{
    if (IsEqualGUID(riid, &IID_IUnknown) || IsEqualGUID(riid, &IID_IMFClockStateSink) ||
        IsEqualGUID(riid, &IID_IMFSampleGrabberSinkCallback)) {
        *out = This;
        InterlockedIncrement(&impl(This)->ref);
        return S_OK;
    }
    *out = NULL;
    return E_NOINTERFACE;
}
static ULONG STDMETHODCALLTYPE gb_addref(IMFSampleGrabberSinkCallback *This) { return (ULONG)InterlockedIncrement(&impl(This)->ref); }
static ULONG STDMETHODCALLTYPE gb_release(IMFSampleGrabberSinkCallback *This) { return (ULONG)InterlockedDecrement(&impl(This)->ref); } /* static storage */
static HRESULT STDMETHODCALLTYPE gb_start(IMFSampleGrabberSinkCallback *This, MFTIME t, LONGLONG o) { return S_OK; }
static HRESULT STDMETHODCALLTYPE gb_stop(IMFSampleGrabberSinkCallback *This, MFTIME t) { return S_OK; }
static HRESULT STDMETHODCALLTYPE gb_pause(IMFSampleGrabberSinkCallback *This, MFTIME t) { return S_OK; }
static HRESULT STDMETHODCALLTYPE gb_restart(IMFSampleGrabberSinkCallback *This, MFTIME t) { return S_OK; }
static HRESULT STDMETHODCALLTYPE gb_rate(IMFSampleGrabberSinkCallback *This, MFTIME t, float r) { return S_OK; }
static HRESULT STDMETHODCALLTYPE gb_clock(IMFSampleGrabberSinkCallback *This, IMFPresentationClock *c) { return S_OK; }
static HRESULT STDMETHODCALLTYPE gb_shutdown(IMFSampleGrabberSinkCallback *This) { return S_OK; }
static HRESULT STDMETHODCALLTYPE gb_sample(IMFSampleGrabberSinkCallback *This, REFGUID major, DWORD flags,
                                           LONGLONG ts, LONGLONG dur, const BYTE *buf, DWORD size)
{
    grabber *g = impl(This);
    InterlockedIncrement(&g->samples);
    if (g->video) {
        vstats *v = g->v;
        LONG pitch = (LONG)(v->width * 4);
        if (v->height && size >= v->width * 4 * v->height) pitch = (LONG)(size / v->height);
        video_ts(v, ts);
        video_frame(v, buf, pitch, size);
    } else {
        audio_data(g->a, buf, size);
    }
    return S_OK;
}

static const IMFSampleGrabberSinkCallbackVtbl gb_vtbl = {
    gb_qi, gb_addref, gb_release, gb_start, gb_stop, gb_pause, gb_restart, gb_rate,
    gb_clock, gb_sample, gb_shutdown,
};

static const char *event_name(MediaEventType t)
{
    static char buf[32];
    switch (t) {
    case MESessionTopologySet: return "MESessionTopologySet";
    case MESessionTopologyStatus: return "MESessionTopologyStatus";
    case MESessionStarted: return "MESessionStarted";
    case MESessionEnded: return "MESessionEnded";
    case MESessionClosed: return "MESessionClosed";
    case MESessionStopped: return "MESessionStopped";
    case MEEndOfPresentation: return "MEEndOfPresentation";
    case MESessionCapabilitiesChanged: return "MESessionCapabilitiesChanged";
    case MESessionNotifyPresentationTime: return "MESessionNotifyPresentationTime";
    case MEError: return "MEError";
    }
    snprintf(buf, sizeof buf, "event_%lu", (unsigned long)t);
    return buf;
}

static HRESULT add_branch(IMFTopology *topo, IMFMediaSource *src, IMFPresentationDescriptor *pd,
                          IMFStreamDescriptor *sd, IMFActivate *act)
{
    IMFTopologyNode *in = NULL, *out = NULL;
    HRESULT hr = MFCreateTopologyNode(MF_TOPOLOGY_SOURCESTREAM_NODE, &in);
    if (SUCCEEDED(hr)) hr = IMFTopologyNode_SetUnknown(in, &MF_TOPONODE_SOURCE, (IUnknown *)src);
    if (SUCCEEDED(hr)) hr = IMFTopologyNode_SetUnknown(in, &MF_TOPONODE_PRESENTATION_DESCRIPTOR, (IUnknown *)pd);
    if (SUCCEEDED(hr)) hr = IMFTopologyNode_SetUnknown(in, &MF_TOPONODE_STREAM_DESCRIPTOR, (IUnknown *)sd);
    if (SUCCEEDED(hr)) hr = IMFTopology_AddNode(topo, in);
    if (SUCCEEDED(hr)) hr = MFCreateTopologyNode(MF_TOPOLOGY_OUTPUT_NODE, &out);
    if (SUCCEEDED(hr)) hr = IMFTopologyNode_SetObject(out, (IUnknown *)act);
    if (SUCCEEDED(hr)) hr = IMFTopologyNode_SetUINT32(out, &MF_TOPONODE_STREAMID, 0);
    if (SUCCEEDED(hr)) hr = IMFTopologyNode_SetUINT32(out, &MF_TOPONODE_NOSHUTDOWN_ON_REMOVE, FALSE);
    if (SUCCEEDED(hr)) hr = IMFTopology_AddNode(topo, out);
    if (SUCCEEDED(hr)) hr = IMFTopologyNode_ConnectOutput(in, 0, out, 0);
    if (in) IMFTopologyNode_Release(in);
    if (out) IMFTopologyNode_Release(out);
    return hr;
}

static const char *run_session(const WCHAR *clip, const char *expect)
{
    static char why[512];
    static vstats v;
    static astats a;
    static grabber gv, ga;
    IMFSourceResolver *res = NULL;
    IUnknown *unk = NULL;
    IMFMediaSource *src = NULL;
    IMFPresentationDescriptor *pd = NULL;
    IMFTopology *topo = NULL;
    IMFMediaSession *ses = NULL;
    IMFActivate *vact = NULL, *aact = NULL;
    MF_OBJECT_TYPE ot = MF_OBJECT_INVALID;
    DWORD n = 0, i;
    int have_v = 0, have_a = 0, started = 0, ended = 0, closed = 0;
    UINT64 duration = 0;
    double fps = 0;
    ULONGLONG t_start = 0, t_end = 0, t_res = 0, deadline;
    HRESULT hr;
    const char *verdict = NULL;
    MediaEventType last = MEUnknown;
    PROPVARIANT pv;

    memset(&v, 0, sizeof v);
    memset(&a, 0, sizeof a);
    memset(&gv, 0, sizeof gv);
    memset(&ga, 0, sizeof ga);
    gv.iface.lpVtbl = (IMFSampleGrabberSinkCallbackVtbl *)&gb_vtbl; gv.ref = 1; gv.video = 1; gv.v = &v;
    ga.iface.lpVtbl = (IMFSampleGrabberSinkCallbackVtbl *)&gb_vtbl; ga.ref = 1; ga.video = 0; ga.a = &a;

    g_phase = "session: resolve";
    t_res = GetTickCount64();
    hr = MFCreateSourceResolver(&res);
    if (SUCCEEDED(hr)) hr = IMFSourceResolver_CreateObjectFromURL(res, clip, MF_RESOLUTION_MEDIASOURCE, NULL, &ot, &unk);
    if (res) IMFSourceResolver_Release(res);
    if (FAILED(hr) || !unk) { snprintf(why, sizeof why, "source resolver failed hr=0x%08lx", (unsigned long)hr); return why; }
    hr = IUnknown_QueryInterface(unk, &IID_IMFMediaSource, (void **)&src);
    IUnknown_Release(unk);
    if (FAILED(hr)) return "resolved object is not a media source";
    kv("session_resolve_ms", "%llu", (unsigned long long)(GetTickCount64() - t_res));
    hr = IMFMediaSource_CreatePresentationDescriptor(src, &pd);
    if (FAILED(hr)) { snprintf(why, sizeof why, "CreatePresentationDescriptor hr=0x%08lx", (unsigned long)hr); goto out; }
    IMFPresentationDescriptor_GetUINT64(pd, &MF_PD_DURATION, &duration);
    hr = MFCreateTopology(&topo);
    if (FAILED(hr)) { verdict = "MFCreateTopology failed"; goto out; }

    IMFPresentationDescriptor_GetStreamDescriptorCount(pd, &n);
    for (i = 0; i < n; i++) {
        BOOL sel = FALSE;
        IMFStreamDescriptor *sd = NULL;
        IMFMediaTypeHandler *th = NULL;
        IMFMediaType *nt = NULL, *ot2 = NULL;
        GUID major = GUID_NULL;
        if (FAILED(IMFPresentationDescriptor_GetStreamDescriptorByIndex(pd, i, &sel, &sd))) continue;
        if (SUCCEEDED(IMFStreamDescriptor_GetMediaTypeHandler(sd, &th))) {
            IMFMediaTypeHandler_GetMajorType(th, &major);
            if (FAILED(IMFMediaTypeHandler_GetCurrentMediaType(th, &nt)))
                IMFMediaTypeHandler_GetMediaTypeByIndex(th, 0, &nt);
        }
        if (nt && IsEqualGUID(&major, &MFMediaType_Video) && !have_v) {
            UINT64 fs = 0;
            describe_native("session_video_native", nt, 1);
            fps = type_fps(nt);
            IMFMediaType_GetUINT64(nt, &MF_MT_FRAME_SIZE, &fs);
            v.width = (UINT32)(fs >> 32); v.height = (UINT32)fs; v.nv12 = 0;
            MFCreateMediaType(&ot2);
            IMFMediaType_SetGUID(ot2, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
            IMFMediaType_SetGUID(ot2, &MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
            IMFMediaType_SetUINT64(ot2, &MF_MT_FRAME_SIZE, fs);
            hr = MFCreateSampleGrabberSinkActivate(ot2, &gv.iface, &vact);
            IMFMediaType_Release(ot2);
            if (SUCCEEDED(hr)) hr = add_branch(topo, src, pd, sd, vact);
            if (SUCCEEDED(hr)) { IMFPresentationDescriptor_SelectStream(pd, i); have_v = 1; }
            else kv("session_video_branch_hr", "0x%08lx", (unsigned long)hr);
        } else if (nt && IsEqualGUID(&major, &MFMediaType_Audio) && !have_a) {
            UINT32 rate = 0, ch = 0;
            describe_native("session_audio_native", nt, 0);
            IMFMediaType_GetUINT32(nt, &MF_MT_AUDIO_SAMPLES_PER_SECOND, &rate);
            IMFMediaType_GetUINT32(nt, &MF_MT_AUDIO_NUM_CHANNELS, &ch);
            if (!rate) rate = 48000;
            if (!ch) ch = 2;
            a.rate = rate; a.channels = ch; a.bits = 16; a.block = ch * 2; a.is_float = 0;
            MFCreateMediaType(&ot2);
            IMFMediaType_SetGUID(ot2, &MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
            IMFMediaType_SetGUID(ot2, &MF_MT_SUBTYPE, &MFAudioFormat_PCM);
            IMFMediaType_SetUINT32(ot2, &MF_MT_AUDIO_NUM_CHANNELS, ch);
            IMFMediaType_SetUINT32(ot2, &MF_MT_AUDIO_SAMPLES_PER_SECOND, rate);
            IMFMediaType_SetUINT32(ot2, &MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
            IMFMediaType_SetUINT32(ot2, &MF_MT_AUDIO_BLOCK_ALIGNMENT, ch * 2);
            IMFMediaType_SetUINT32(ot2, &MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * ch * 2);
            IMFMediaType_SetUINT32(ot2, &MF_MT_ALL_SAMPLES_INDEPENDENT, TRUE);
            hr = MFCreateSampleGrabberSinkActivate(ot2, &ga.iface, &aact);
            IMFMediaType_Release(ot2);
            if (SUCCEEDED(hr)) hr = add_branch(topo, src, pd, sd, aact);
            if (SUCCEEDED(hr)) { IMFPresentationDescriptor_SelectStream(pd, i); have_a = 1; }
            else kv("session_audio_branch_hr", "0x%08lx", (unsigned long)hr);
        } else {
            IMFPresentationDescriptor_DeselectStream(pd, i);
        }
        if (nt) IMFMediaType_Release(nt);
        if (th) IMFMediaTypeHandler_Release(th);
        IMFStreamDescriptor_Release(sd);
    }
    if (!have_v) { verdict = "no video branch could be built"; goto out; }

    g_phase = "session: topology";
    hr = MFCreateMediaSession(NULL, &ses);
    if (FAILED(hr)) { snprintf(why, sizeof why, "MFCreateMediaSession hr=0x%08lx", (unsigned long)hr); goto out; }
    t_res = GetTickCount64();
    hr = IMFMediaSession_SetTopology(ses, 0, topo);
    if (FAILED(hr)) { snprintf(why, sizeof why, "SetTopology hr=0x%08lx", (unsigned long)hr); goto out; }

    deadline = GetTickCount64() + 20000;
    PropVariantInit(&pv);
    while (!ended && GetTickCount64() < deadline) {
        IMFMediaEvent *ev = NULL;
        MediaEventType et = MEUnknown;
        HRESULT st = S_OK;
        hr = IMFMediaSession_GetEvent(ses, MF_EVENT_FLAG_NO_WAIT, &ev);
        if (hr == MF_E_NO_EVENTS_AVAILABLE) { Sleep(5); continue; }
        if (FAILED(hr)) { snprintf(why, sizeof why, "GetEvent hr=0x%08lx", (unsigned long)hr); goto out; }
        IMFMediaEvent_GetType(ev, &et);
        IMFMediaEvent_GetStatus(ev, &st);
        last = et;
        if (FAILED(st)) {
            snprintf(why, sizeof why, "%s failed hr=0x%08lx%s", event_name(et), (unsigned long)st,
                     st == (HRESULT)MF_E_TOPO_CODEC_NOT_FOUND ? " (no decoder/converter for the topology)" : "");
            IMFMediaEvent_Release(ev);
            goto out;
        }
        if (et == MESessionTopologyStatus) {
            UINT32 status = 0;
            IMFMediaEvent_GetUINT32(ev, &MF_EVENT_TOPOLOGY_STATUS, &status);
            if (status == MF_TOPOSTATUS_READY && !started) {
                kv("session_topology", "ready");
                kv("session_topology_ms", "%llu", (unsigned long long)(GetTickCount64() - t_res));
                g_phase = "session: playing";
                hr = IMFMediaSession_Start(ses, &GUID_NULL, &pv);
                if (FAILED(hr)) { snprintf(why, sizeof why, "Start hr=0x%08lx", (unsigned long)hr); IMFMediaEvent_Release(ev); goto out; }
                started = 1;
            }
        } else if (et == MESessionStarted) {
            t_start = GetTickCount64();
        } else if (et == MEEndOfPresentation || et == MESessionEnded) {
            t_end = GetTickCount64();
            ended = 1;
        }
        IMFMediaEvent_Release(ev);
    }
    if (!ended) {
        snprintf(why, sizeof why, "session did not reach end of presentation in 20 s (last event %s, %d video / %d audio samples)",
                 event_name(last), (int)gv.samples, (int)ga.samples);
        goto out;
    }
    kv("session_play_ms", "%llu", (unsigned long long)(t_start && t_end ? t_end - t_start : 0));
    kv("session_duration_s", "%.3f", duration / HNS_PER_S);

    g_phase = "session: close";
    IMFMediaSession_Close(ses);
    deadline = GetTickCount64() + 5000;
    while (!closed && GetTickCount64() < deadline) {
        IMFMediaEvent *ev = NULL;
        MediaEventType et = MEUnknown;
        hr = IMFMediaSession_GetEvent(ses, MF_EVENT_FLAG_NO_WAIT, &ev);
        if (hr == MF_E_NO_EVENTS_AVAILABLE) { Sleep(5); continue; }
        if (FAILED(hr)) break;
        IMFMediaEvent_GetType(ev, &et);
        if (et == MESessionClosed) closed = 1;
        IMFMediaEvent_Release(ev);
    }
    kv("session_closed", "%d", closed);
    verdict = verify("session", &v, &a, (LONGLONG)duration, fps, expect, have_a);
    goto done;

out:
    if (!verdict) verdict = why;
done:
    if (src) IMFMediaSource_Shutdown(src);
    if (ses) { IMFMediaSession_Shutdown(ses); IMFMediaSession_Release(ses); }
    if (vact) { IMFActivate_ShutdownObject(vact); IMFActivate_Release(vact); }
    if (aact) { IMFActivate_ShutdownObject(aact); IMFActivate_Release(aact); }
    if (topo) IMFTopology_Release(topo);
    if (pd) IMFPresentationDescriptor_Release(pd);
    if (src) IMFMediaSource_Release(src);
    return verdict;
}

/* ---- main ------------------------------------------------------------------ */

static void usage(void)
{
    printf("usage: mfplay.exe [--clip PATH] [--mode reader|session|all] [--expect RGBW] [--timeout S] [--require-env NAME]...\n");
}

/* A bare file name: next to the exe, then ..\media\ (testapps/bin, testapps/media). */
static void resolve_clip(const WCHAR *name, WCHAR *out, size_t n)
{
    WCHAR exe[MAX_PATH], *slash;
    static const WCHAR *dirs[] = { L"", L"..\\media\\" };
    unsigned i;
    GetModuleFileNameW(NULL, exe, MAX_PATH);
    slash = wcsrchr(exe, L'\\');
    if (slash) slash[1] = 0;
    for (i = 0; i < 2; i++) {
        _snwprintf(out, n, L"%ls%ls%ls", exe, dirs[i], name);
        if (GetFileAttributesW(out) != INVALID_FILE_ATTRIBUTES) return;
    }
    _snwprintf(out, n, L"%ls%ls", exe, name);
}

static void default_clip(WCHAR *out, size_t n) { resolve_clip(L"clip.mp4", out, n); }

static int is_bare_name(const WCHAR *p)
{
    return !wcschr(p, L'\\') && !wcschr(p, L'/') && !wcschr(p, L':');
}

int wmain(int argc, wchar_t **argv)
{
    static WCHAR clip[1024];
    char mode[16] = "all", expect[32] = "RGBW";
    const char *rv = NULL, *sv = NULL;
    WIN32_FILE_ATTRIBUTE_DATA fa;
    HRESULT hr;
    HANDLE th;
    int i;

    setvbuf(stdout, NULL, _IOLBF, 4096);
    clip[0] = 0;
    for (i = 1; i < argc; i++) {
        const wchar_t *a = argv[i];
        const wchar_t *val = (i + 1 < argc) ? argv[i + 1] : NULL;
        if (!wcscmp(a, L"--help") || !wcscmp(a, L"-h") || !wcscmp(a, L"/?")) { usage(); return 0; }
        if (!val) goto bad;
        if (!wcscmp(a, L"--clip")) { lstrcpynW(clip, val, 1024); i++; }
        else if (!wcscmp(a, L"--mode")) {
            snprintf(mode, sizeof mode, "%s", utf8(val)); i++;
            if (strcmp(mode, "reader") && strcmp(mode, "session") && strcmp(mode, "all")) goto bad;
        } else if (!wcscmp(a, L"--expect")) { snprintf(expect, sizeof expect, "%s", utf8(val)); i++; }
        else if (!wcscmp(a, L"--timeout")) { g_timeout_s = _wtoi(val); i++; if (g_timeout_s < 0) goto bad; }
        else if (!wcscmp(a, L"--require-env")) {
            if (g_n_required_env == MAX_REQUIRED_ENV || !val[0]) goto bad;
            g_required_env[g_n_required_env++] = val; i++;
        }
        else goto bad;
        continue;
    bad:
        usage();
        printf("FAIL mf bad-args '%s'\n", utf8(a));
        return 2;
    }
    if (!clip[0]) default_clip(clip, 1024);
    else if (is_bare_name(clip)) {
        WCHAR name[1024];
        lstrcpynW(name, clip, 1024);
        resolve_clip(name, clip, 1024);
    }

    kv("program", "mfplay.exe");
    kv("pointer_size", "%u", (unsigned)sizeof(void *));
    /* Preconditions first: nothing below may start COM, Media Foundation or a
     * decoder (and with it GStreamer) in an environment the case does not allow. */
    for (i = 0; i < g_n_required_env; i++) {
        WCHAR one[2];
        /* 0: unset or empty (an empty GST_REGISTRY is GStreamer's default location too). */
        if (GetEnvironmentVariableW(g_required_env[i], one, 2) == 0) {
            printf("FAIL mf not run: %s is not set in this process's environment (GStreamer would "
                   "write its registry under $HOME/.cache; CCR-0R.2-1 item 3)\n", utf8(g_required_env[i]));
            fflush(stdout);
            return 1;
        }
        kv("required_env", "%s", utf8(g_required_env[i]));
    }
    sysinfo_print();
    kv("clip", "%s", utf8(clip));
    kv("mode", "%s", mode);
    kv("expect", "%s", expect);

    g_done_event = CreateEventA(NULL, TRUE, FALSE, NULL);
    if (g_timeout_s > 0 && (th = CreateThread(NULL, 0, watchdog, NULL, 0, NULL))) CloseHandle(th);

    if (!GetFileAttributesExW(clip, GetFileExInfoStandard, &fa)) {
        printf("FAIL mf setup: clip not found (err %lu)\n", GetLastError());
        return 1;
    }
    kv("clip_bytes", "%lu", (unsigned long)fa.nFileSizeLow);

    g_phase = "startup";
    hr = CoInitializeEx(NULL, COINIT_MULTITHREADED);
    if (FAILED(hr)) { printf("FAIL mf setup: CoInitializeEx hr=0x%08lx\n", (unsigned long)hr); return 1; }
    hr = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    if (FAILED(hr)) { printf("FAIL mf setup: MFStartup hr=0x%08lx\n", (unsigned long)hr); return 1; }
    kv("mf_startup", "ok");

    if (!strcmp(mode, "reader") || !strcmp(mode, "all")) {
        rv = run_reader(clip, expect);
        kv("reader_verdict", "%s%s", rv ? "FAIL " : "PASS", rv ? rv : "");
    }
    if (!strcmp(mode, "session") || !strcmp(mode, "all")) {
        sv = run_session(clip, expect);
        kv("session_verdict", "%s%s", sv ? "FAIL " : "PASS", sv ? sv : "");
    }
    g_phase = "shutdown";

    if (rv) printf("FAIL mf reader: %s\n", rv);
    else if (sv) printf("FAIL mf session: %s\n", sv);
    else printf("PASS mf\n");
    fflush(stdout);
    SetEvent(g_done_event);
    MFShutdown();
    CoUninitialize();
    return (rv || sv) ? 1 : 0;
}
