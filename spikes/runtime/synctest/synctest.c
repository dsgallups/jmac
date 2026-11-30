/* synctest: micro-benchmark of Win32 sync primitives, to tell whether Wine's in-process sync
 * (msync/esync) is active. Without it, every wait and every SetEvent is a wineserver round trip.
 *
 *   synctest.exe [--iters N]
 * Prints key=value lines and "PASS synctest". Build: x86_64-w64-mingw32-gcc -O2 -o synctest.exe synctest.c
 */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static HANDLE ev_a, ev_b;
static volatile LONG stop_flag;
static int iters = 20000;

static double now_us(void)
{
    static LARGE_INTEGER f;
    LARGE_INTEGER c;
    if (!f.QuadPart) QueryPerformanceFrequency(&f);
    QueryPerformanceCounter(&c);
    return (double)c.QuadPart * 1e6 / (double)f.QuadPart;
}

static DWORD WINAPI ponger(void *arg)
{
    (void)arg;
    for (;;)
    {
        if (WaitForSingleObject(ev_a, INFINITE) != WAIT_OBJECT_0) return 1;
        if (stop_flag) return 0;
        SetEvent(ev_b);
    }
}

int main(int argc, char **argv)
{
    int i;
    double t0, t1;
    HANDLE th, sig, objs[2], sem, mtx;
    DWORD r = 0;

    for (i = 1; i < argc; i++)
        if (!strcmp(argv[i], "--iters") && i + 1 < argc) iters = atoi(argv[++i]);
    setvbuf(stdout, NULL, _IOLBF, 0);
    printf("program=synctest\npointer_size=%d\niters=%d\n", (int)sizeof(void *), iters);

    /* 1. cross-thread ping-pong with two auto-reset events (wake-up latency) */
    ev_a = CreateEventW(NULL, FALSE, FALSE, NULL);
    ev_b = CreateEventW(NULL, FALSE, FALSE, NULL);
    th = CreateThread(NULL, 0, ponger, NULL, 0, NULL);
    for (i = 0; i < 200; i++) { SetEvent(ev_a); WaitForSingleObject(ev_b, INFINITE); } /* warm-up */
    t0 = now_us();
    for (i = 0; i < iters; i++)
    {
        SetEvent(ev_a);
        if (WaitForSingleObject(ev_b, 5000) != WAIT_OBJECT_0) { printf("FAIL synctest ping-pong timeout at %d\n", i); return 1; }
    }
    t1 = now_us();
    printf("pingpong_us=%.2f\n", (t1 - t0) / iters);
    stop_flag = 1; SetEvent(ev_a); WaitForSingleObject(th, 5000); CloseHandle(th);

    /* 2. uncontended wait on an already-signaled manual-reset event */
    sig = CreateEventW(NULL, TRUE, TRUE, NULL);
    t0 = now_us();
    for (i = 0; i < iters * 5; i++) WaitForSingleObject(sig, 0);
    t1 = now_us();
    printf("wait_signaled_us=%.3f\n", (t1 - t0) / (iters * 5));

    /* 3. SetEvent + ResetEvent pair (state changes) */
    t0 = now_us();
    for (i = 0; i < iters * 5; i++) { ResetEvent(sig); SetEvent(sig); }
    t1 = now_us();
    printf("reset_set_us=%.3f\n", (t1 - t0) / (iters * 5));

    /* 4. WaitForMultipleObjects(any) where the 2nd object is signaled */
    objs[0] = CreateEventW(NULL, TRUE, FALSE, NULL);
    objs[1] = sig;
    t0 = now_us();
    for (i = 0; i < iters * 5; i++) r = WaitForMultipleObjects(2, objs, FALSE, 0);
    t1 = now_us();
    printf("wfmo_us=%.3f\nwfmo_last=%lu\n", (t1 - t0) / (iters * 5), (unsigned long)r);

    /* 5. semaphore release+wait and mutex wait+release (uncontended) */
    sem = CreateSemaphoreW(NULL, 0, 1, NULL);
    mtx = CreateMutexW(NULL, FALSE, NULL);
    t0 = now_us();
    for (i = 0; i < iters * 5; i++) { ReleaseSemaphore(sem, 1, NULL); WaitForSingleObject(sem, 0); }
    t1 = now_us();
    printf("sem_release_wait_us=%.3f\n", (t1 - t0) / (iters * 5));
    t0 = now_us();
    for (i = 0; i < iters * 5; i++) { WaitForSingleObject(mtx, 0); ReleaseMutex(mtx); }
    t1 = now_us();
    printf("mutex_wait_release_us=%.3f\n", (t1 - t0) / (iters * 5));

    printf("PASS synctest\n");
    return 0;
}
