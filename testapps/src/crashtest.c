/* crashtest.exe / crashtest32.exe: dies on a NULL dereference (WP-0.4).
 *
 * The supervisor's crash path in one program: it prints its sysinfo lines,
 * then `crashtest: dereferencing NULL`, then reads address 0. Under Wine the
 * process gets an access violation. With `winedbg.exe=d` (the base
 * WINEDLLOVERRIDES, ARCHITECTURE §11.3) Wine prints
 * `Unhandled page fault on read access to 0000000000000000` and the process
 * exits at once; without it WineDbg attaches and the process hangs, which is
 * exactly what the watchdog tests need to see.
 *
 *   --delay-ms N   sleep N ms before crashing (default 0)
 *   --write        write to address 0 instead of reading it
 *
 * It never prints PASS: the expected verdict is a crash. */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "sysinfo.h"

int main(int argc, char **argv)
{
    int i, write_null = 0;
    DWORD delay_ms = 0;
    volatile int *volatile p = NULL;

    for (i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--delay-ms") && i + 1 < argc)
            delay_ms = (DWORD)strtoul(argv[++i], NULL, 10);
        else if (!strcmp(argv[i], "--write"))
            write_null = 1;
        else {
            printf("FAIL crashtest unknown argument %s\n", argv[i]);
            return 2;
        }
    }

    printf("app=crashtest\n");
    printf("ptr_bits=%u\n", (unsigned)(sizeof(void *) * 8));
    sysinfo_print();
    if (delay_ms) {
        printf("delay_ms=%lu\n", (unsigned long)delay_ms);
        fflush(stdout);
        Sleep(delay_ms);
    }
    printf("crashtest: dereferencing NULL (%s)\n", write_null ? "write" : "read");
    fflush(stdout);

    if (write_null)
        *p = 42;
    else
        printf("value=%d\n", *p);

    /* Not reached unless the access was somehow allowed. */
    printf("FAIL crashtest survived a NULL dereference\n");
    return 1;
}
