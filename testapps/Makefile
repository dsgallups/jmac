# wintomac Windows test programs, cross-built on macOS with mingw-w64.
# Copied from spikes/testapps by WP-0.4 (spikes/ stays untouched); built by `cargo xtask testapps`.
# WP-1.7 moved in mfplay, d3d8tri and d3d9rb from tools/m0r/testapps (frozen after M0-R) and
# added audiotest and nethello (C#, Homebrew Mono's mcs). WP-4.4a (M4) added ddrawtri32 and
# drmexit (WP-4.1's select_ programs) and fakesetup and fakegame (WP-4.7's installer case).
#
#   make            build everything (x86_64 + i686) into bin/
#   make x64        x86_64 programs only
#   make x86        i686 (32-bit) programs only
#   make imports    show each exe's DLL imports (sanity check: no mingw DLLs)
#   make spirv      regenerate src/gen/*.h from src/shaders/* (needs glslang)
#   make clean      remove bin/ (fakesetup's intermediates are in bin/obj/, so `cargo xtask
#                   testapps --clean`, which removes bin/, removes them too)
#
# Naming: <name>.exe is x86_64 and <name>32.exe is i686, except hello64.exe /
# hello32.exe; ddrawtri is i686 only (ddrawtri32.exe) and drmexit x86_64 only. Tools:
# `brew install mingw-w64 vulkan-headers mono` (windres comes with mingw-w64; glslang only for
# `make spirv`; the generated SPIR-V headers are checked in; ffmpeg only for `make clips`; perl,
# which macOS ships, for check-fakesetup.pl).

CC64    ?= x86_64-w64-mingw32-gcc
CC32    ?= i686-w64-mingw32-gcc
OBJDUMP ?= x86_64-w64-mingw32-objdump
WINDRES64 ?= x86_64-w64-mingw32-windres
WINDRES32 ?= i686-w64-mingw32-windres
GLSLANG ?= glslangValidator
MCS     ?= mcs
VULKAN_INC ?= $(shell brew --prefix vulkan-headers 2>/dev/null)/include

SRC := src
BIN := bin
# fakesetup's intermediates. Under bin/ so that removing bin/ (`make clean`, `cargo xtask testapps
# --clean`) removes them too; nothing in it is named *.exe, and the consumers of bin/ (xtask's
# machine check, the wtm-pe tests, app/scripts/build-sidecars.mjs) read only bin/*.exe.
OBJ := $(BIN)/obj

CFLAGS  ?= -O2
CFLAGS  += -std=gnu11 -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers \
           -Wno-cast-function-type -D__USE_MINGW_ANSI_STDIO=1 -I$(SRC)
# Static libgcc/winpthread: the exes need only system DLLs.
LDFLAGS ?= -static -static-libgcc -s

COMMON  := $(SRC)/common.c $(SRC)/sysinfo.c
HDRS    := $(wildcard $(SRC)/*.h) $(wildcard $(SRC)/gen/*.h)

HAVE_VK := $(if $(wildcard $(VULKAN_INC)/vulkan/vulkan.h),1,)
HAVE_MCS := $(shell command -v $(MCS) 2>/dev/null)

X64 := hello64 d3d8tri d3d9tri d3d9rb d3d11tri d3d12tri gltri inputtest crashtest nowindow mfplay audiotest \
       drmexit fakegame fakesetup $(if $(HAVE_VK),vktri,) $(if $(HAVE_MCS),nethello,)
X86 := hello32 d3d8tri32 d3d9tri32 d3d9rb32 d3d11tri32 d3d12tri32 gltri32 inputtest32 crashtest32 nowindow32 \
       audiotest32 ddrawtri32 fakegame32 fakesetup32 $(if $(HAVE_VK),vktri32,)
# mfplay's CC0 clips (media/COPYING) sit next to the exe, so `--clip clip.wmv` resolves.
MEDIA := $(BIN)/clip.mp4 $(BIN)/clip.wmv

.PHONY: all x64 x86 clean imports spirv list clips
all: x64 x86
ifeq ($(HAVE_VK),)
	@echo "warning: vulkan headers not found at $(VULKAN_INC); vktri skipped (brew install vulkan-headers)"
endif
ifeq ($(HAVE_MCS),)
	@echo "warning: $(MCS) not found; nethello skipped (brew install mono)"
endif
x64: $(X64:%=$(BIN)/%.exe) $(MEDIA)
x86: $(X86:%=$(BIN)/%.exe)

$(BIN) $(OBJ):
	mkdir -p $@

# $(call prog,name64,name32,sources,libs,extra-cflags)
define prog
$(BIN)/$(1).exe: $(3) $(HDRS) Makefile | $(BIN)
	$$(CC64) $$(CFLAGS) $(5) -o $$@ $(3) $$(LDFLAGS) $(4)
$(BIN)/$(2).exe: $(3) $(HDRS) Makefile | $(BIN)
	$$(CC32) $$(CFLAGS) $(5) -o $$@ $(3) $$(LDFLAGS) $(4)
endef

$(eval $(call prog,hello64,hello32,$(SRC)/hello.c $(SRC)/sysinfo.c,,))
$(eval $(call prog,d3d9tri,d3d9tri32,$(SRC)/d3d9tri.c $(COMMON),-ld3d9 -lgdi32 -luser32,))
# d3d9rb: the same source with WP-0R.2's variant key (the readback is in d3d9tri itself now).
$(eval $(call prog,d3d9rb,d3d9rb32,$(SRC)/d3d9tri.c $(COMMON),-ld3d9 -lgdi32 -luser32,-DD3D9RB))
# d3d8.dll is loaded at run time (mingw ships no x86_64 libd3d8.a).
$(eval $(call prog,d3d8tri,d3d8tri32,$(SRC)/d3d8tri.c $(COMMON),-lgdi32 -luser32,))
$(eval $(call prog,d3d11tri,d3d11tri32,$(SRC)/d3d11tri.c $(COMMON),-ld3d11 -ldxgi -ldxguid -lgdi32 -luser32,))
$(eval $(call prog,d3d12tri,d3d12tri32,$(SRC)/d3d12tri.c $(COMMON),-ld3d12 -ldxgi -ldxguid -lgdi32 -luser32,))
$(eval $(call prog,gltri,gltri32,$(SRC)/gltri.c $(COMMON),-lopengl32 -lgdi32 -luser32,))
$(eval $(call prog,vktri,vktri32,$(SRC)/vktri.c $(COMMON),-lgdi32 -luser32,-isystem $(VULKAN_INC)))
# inputtest: its Windows-free half (src/inputtest_core.h) is run on the Mac by a host test (host/),
# which does not build inputtest.c. -Werror=unused-function makes a core function that inputtest.c
# no longer calls fail the build, instead of leaving a program that lacks what the host test passed.
$(eval $(call prog,inputtest,inputtest32,$(SRC)/inputtest.c $(SRC)/sysinfo.c,-ldinput8 -ldxguid -lgdi32 -luser32,-Werror=unused-function))
$(eval $(call prog,crashtest,crashtest32,$(SRC)/crashtest.c $(SRC)/sysinfo.c,,))
# nowindow: no import libraries. --hidden-window (WP-4.2 R11) loads user32.dll at run time, so the
# exe imports no USER32.dll and its default run stays the windowless control (`make imports`).
$(eval $(call prog,nowindow,nowindow32,$(SRC)/nowindow.c $(SRC)/sysinfo.c,,))
$(eval $(call prog,audiotest,audiotest32,$(SRC)/audiotest.c $(SRC)/sysinfo.c,-lole32 -luuid,))

# WP-4.4a: WP-4.1's select_ programs (adopted from wp/4.1-self-healing-backends).
# ddrawtri: i686 only (DirectDraw titles and cnc-ddraw's ddraw.dll are 32-bit); it loads ddraw.dll
# by name, so it needs no import library (gdi32 is for its `dpi=` key).
$(BIN)/ddrawtri32.exe: $(SRC)/ddrawtri.c $(SRC)/sysinfo.c $(HDRS) Makefile | $(BIN)
	$(CC32) $(CFLAGS) -o $@ $(SRC)/ddrawtri.c $(SRC)/sysinfo.c $(LDFLAGS) -lgdi32 -luser32
# drmexit: x86_64 only; it links d3d11.dll, as the D3D11 title it plays does.
$(BIN)/drmexit.exe: $(SRC)/drmexit.c $(SRC)/sysinfo.c $(HDRS) Makefile | $(BIN)
	$(CC64) $(CFLAGS) -o $@ $(SRC)/drmexit.c $(SRC)/sysinfo.c $(LDFLAGS) -ld3d11

# WP-4.4a: WP-4.7's fake Inno Setup installer and the game it installs.
$(eval $(call prog,fakegame,fakegame32,$(SRC)/fakegame.c $(SRC)/sysinfo.c,-lgdi32 -luser32,-municode))
# fakesetup<arch>.exe = the program (with fakesetup.rc's version resource), then Inno's 64-byte
# setup ID (NUL-padded), then the payload: Inno Setup keeps its setup data after the PE image too.
# check-fakesetup.pl checks that layout on every build before the installer lands in bin/. The
# linked program is $(OBJ)/fakesetup<bits>.pe: not *.exe, so nothing mistakes it for a test app.
INNO_SETUP_ID := Inno Setup Setup Data (6.4.0) (u)
CHECK_FAKESETUP := perl -w check-fakesetup.pl
$(OBJ)/setup-id.bin: Makefile | $(OBJ)
	printf '%s' '$(INNO_SETUP_ID)' > $@.tmp && head -c $$((64 - $$(wc -c < $@.tmp))) /dev/zero >> $@.tmp && mv $@.tmp $@
$(OBJ)/fakesetup64.res.o: $(SRC)/fakesetup.rc Makefile | $(OBJ)
	$(WINDRES64) -O coff -i $< -o $@
$(OBJ)/fakesetup32.res.o: $(SRC)/fakesetup.rc Makefile | $(OBJ)
	$(WINDRES32) -O coff -i $< -o $@
$(OBJ)/fakesetup64.pe: $(SRC)/fakesetup.c $(SRC)/sysinfo.c $(OBJ)/fakesetup64.res.o $(HDRS) Makefile | $(OBJ)
	$(CC64) $(CFLAGS) -municode -o $@ $(SRC)/fakesetup.c $(SRC)/sysinfo.c $(OBJ)/fakesetup64.res.o $(LDFLAGS) -luser32
$(OBJ)/fakesetup32.pe: $(SRC)/fakesetup.c $(SRC)/sysinfo.c $(OBJ)/fakesetup32.res.o $(HDRS) Makefile | $(OBJ)
	$(CC32) $(CFLAGS) -municode -o $@ $(SRC)/fakesetup.c $(SRC)/sysinfo.c $(OBJ)/fakesetup32.res.o $(LDFLAGS) -luser32
# $(call installer,linked,payload): cat, check, then move into place (a failed check leaves no exe).
define installer
	cat $(1) $(OBJ)/setup-id.bin $(2) > $@.tmp
	$(CHECK_FAKESETUP) $@.tmp $(OBJ)/setup-id.bin $(2) $(1) || { rm -f $@.tmp; exit 1; }
	chmod 755 $@.tmp && mv $@.tmp $@
endef
$(BIN)/fakesetup.exe: $(OBJ)/fakesetup64.pe $(OBJ)/setup-id.bin $(BIN)/fakegame.exe check-fakesetup.pl | $(BIN)
	$(call installer,$(OBJ)/fakesetup64.pe,$(BIN)/fakegame.exe)
$(BIN)/fakesetup32.exe: $(OBJ)/fakesetup32.pe $(OBJ)/setup-id.bin $(BIN)/fakegame32.exe check-fakesetup.pl | $(BIN)
	$(call installer,$(OBJ)/fakesetup32.pe,$(BIN)/fakegame32.exe)

# Media Foundation (x64 only, as in WP-0R.2).
MFLIBS := -lmfreadwrite -lmfplat -lmf -lmfuuid -lole32 -luuid -lpropsys
$(BIN)/mfplay.exe: $(SRC)/mfplay.c $(SRC)/sysinfo.c $(HDRS) Makefile | $(BIN)
	$(CC64) $(CFLAGS) -municode -o $@ $(SRC)/mfplay.c $(SRC)/sysinfo.c $(LDFLAGS) $(MFLIBS)

$(BIN)/clip.%: media/clip.% | $(BIN)
	cp -f $< $@

# .NET Framework 4 (4.5 profile) console + WinForms, x64 PE32+; runs on the prefix's wine-mono.
$(BIN)/nethello.exe: $(SRC)/nethello.cs Makefile | $(BIN)
	$(MCS) -nologo -sdk:4.5 -platform:x64 -target:exe -optimize+ -r:System.Windows.Forms.dll -r:System.Drawing.dll \
	    -out:$@ $(SRC)/nethello.cs

imports: all
	@for f in $(filter-out $(BIN)/nethello.exe,$(wildcard $(BIN)/*.exe)); do \
	  printf '%-18s %s\n' "$$(basename $$f)" "$$($(OBJDUMP) -p $$f | awk '/DLL Name/ { if ($$3 ~ /^api-ms-win-crt-/) crt=1; else printf "%s ", $$3 } END { if (crt) printf "(ucrt api-ms-win-crt-*)" }')"; \
	done

spirv:
	$(GLSLANG) -V --vn tri_vert_spv -o $(SRC)/gen/tri_vert_spv.h $(SRC)/shaders/tri.vert
	$(GLSLANG) -V --vn tri_frag_spv -o $(SRC)/gen/tri_frag_spv.h $(SRC)/shaders/tri.frag

list:
	@echo $(X64:%=$(BIN)/%.exe) $(X86:%=$(BIN)/%.exe)

clips:
	bash media/mkclip.sh

clean:
	rm -rf $(BIN)
