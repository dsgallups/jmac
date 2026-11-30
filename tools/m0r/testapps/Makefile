# M0-R (WP-0R.2) test programs, cross-built on macOS with mingw-w64.
# They move into testapps/ in WP-1.7; until then this directory is frozen after M0-R.
#
#   make            mfplay.exe, d3d8tri.exe, d3d8tri32.exe (+ the d3d9rb cross-check) into bin/
#   make imports    show each exe's DLL imports (no mingw runtime DLLs allowed)
#   make clips      regenerate media/clip.{mp4,wmv} (needs ffmpeg with libx264)
#   make clean
#
# common.c/common.h/sysinfo.c/sysinfo.h are copies of spikes/testapps/src, and d3d9rb.c is
# spikes/testapps/src/d3d9tri.c plus a pixel readback (spikes/ stays untouched).

CC64    ?= x86_64-w64-mingw32-gcc
CC32    ?= i686-w64-mingw32-gcc
OBJDUMP ?= x86_64-w64-mingw32-objdump

SRC := src
BIN := bin

CFLAGS  ?= -O2
CFLAGS  += -std=gnu11 -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers \
           -Wno-cast-function-type -D__USE_MINGW_ANSI_STDIO=1 -I$(SRC)
LDFLAGS ?= -static -static-libgcc -s

HDRS := $(wildcard $(SRC)/*.h)
TRI  := $(SRC)/d3d8tri.c $(SRC)/common.c $(SRC)/sysinfo.c
D3D9 := $(SRC)/d3d9rb.c $(SRC)/common.c $(SRC)/sysinfo.c
MF   := $(SRC)/mfplay.c $(SRC)/sysinfo.c
MFLIBS := -lmfreadwrite -lmfplat -lmf -lmfuuid -lole32 -luuid -lpropsys

.PHONY: all clean imports clips
all: $(BIN)/mfplay.exe $(BIN)/d3d8tri.exe $(BIN)/d3d8tri32.exe $(BIN)/d3d9rb.exe $(BIN)/d3d9rb32.exe

$(BIN):
	mkdir -p $@

# d3d8.dll is loaded at run time (mingw ships no x86_64 libd3d8.a).
$(BIN)/d3d8tri.exe: $(TRI) $(HDRS) Makefile | $(BIN)
	$(CC64) $(CFLAGS) -o $@ $(TRI) $(LDFLAGS) -lgdi32 -luser32
$(BIN)/d3d8tri32.exe: $(TRI) $(HDRS) Makefile | $(BIN)
	$(CC32) $(CFLAGS) -o $@ $(TRI) $(LDFLAGS) -lgdi32 -luser32

# Cross-check only: the spike's d3d9tri plus back-buffer readback.
$(BIN)/d3d9rb.exe: $(D3D9) $(HDRS) Makefile | $(BIN)
	$(CC64) $(CFLAGS) -o $@ $(D3D9) $(LDFLAGS) -ld3d9 -lgdi32 -luser32
$(BIN)/d3d9rb32.exe: $(D3D9) $(HDRS) Makefile | $(BIN)
	$(CC32) $(CFLAGS) -o $@ $(D3D9) $(LDFLAGS) -ld3d9 -lgdi32 -luser32

$(BIN)/mfplay.exe: $(MF) $(HDRS) Makefile | $(BIN)
	$(CC64) $(CFLAGS) -municode -o $@ $(MF) $(LDFLAGS) $(MFLIBS)

imports: all
	@for f in $(BIN)/*.exe; do \
	  printf '%-16s %s\n' "$$(basename $$f)" "$$($(OBJDUMP) -p $$f | awk '/DLL Name/ { if ($$3 ~ /^api-ms-win-crt-/) crt=1; else printf "%s ", $$3 } END { if (crt) printf "(ucrt api-ms-win-crt-*)" }')"; \
	done

clips:
	bash media/mkclip.sh

clean:
	rm -rf $(BIN)
