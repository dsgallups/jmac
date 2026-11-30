# wintomac Windows test programs, cross-built on macOS with mingw-w64.
#
#   make            build everything (x86_64 + i686) into bin/
#   make x64        x86_64 programs only
#   make x86        i686 (32-bit) programs only
#   make imports    show each exe's DLL imports (sanity check: no mingw DLLs)
#   make spirv      regenerate src/gen/*.h from src/shaders/* (needs glslang)
#   make clean
#
# Naming: <name>.exe is x86_64 and <name>32.exe is i686, except hello64.exe /
# hello32.exe. Tools: `brew install mingw-w64 vulkan-headers` (glslang only for
# `make spirv`; the generated SPIR-V headers are checked in).

CC64    ?= x86_64-w64-mingw32-gcc
CC32    ?= i686-w64-mingw32-gcc
OBJDUMP ?= x86_64-w64-mingw32-objdump
GLSLANG ?= glslangValidator
VULKAN_INC ?= $(shell brew --prefix vulkan-headers 2>/dev/null)/include

SRC := src
BIN := bin

CFLAGS  ?= -O2
CFLAGS  += -std=gnu11 -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers \
           -Wno-cast-function-type -D__USE_MINGW_ANSI_STDIO=1 -I$(SRC)
# Static libgcc/winpthread: the exes need only system DLLs.
LDFLAGS ?= -static -static-libgcc -s

COMMON  := $(SRC)/common.c $(SRC)/sysinfo.c
HDRS    := $(wildcard $(SRC)/*.h) $(wildcard $(SRC)/gen/*.h)

HAVE_VK := $(if $(wildcard $(VULKAN_INC)/vulkan/vulkan.h),1,)

X64 := hello64 d3d9tri d3d11tri d3d12tri gltri inputtest $(if $(HAVE_VK),vktri,)
X86 := hello32 d3d9tri32 d3d11tri32 d3d12tri32 gltri32 inputtest32 $(if $(HAVE_VK),vktri32,)

.PHONY: all x64 x86 clean imports spirv list
all: x64 x86
ifeq ($(HAVE_VK),)
	@echo "warning: vulkan headers not found at $(VULKAN_INC); vktri skipped (brew install vulkan-headers)"
endif
x64: $(X64:%=$(BIN)/%.exe)
x86: $(X86:%=$(BIN)/%.exe)

$(BIN):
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
$(eval $(call prog,d3d11tri,d3d11tri32,$(SRC)/d3d11tri.c $(COMMON),-ld3d11 -ldxgi -ldxguid -lgdi32 -luser32,))
$(eval $(call prog,d3d12tri,d3d12tri32,$(SRC)/d3d12tri.c $(COMMON),-ld3d12 -ldxgi -ldxguid -lgdi32 -luser32,))
$(eval $(call prog,gltri,gltri32,$(SRC)/gltri.c $(COMMON),-lopengl32 -lgdi32 -luser32,))
$(eval $(call prog,vktri,vktri32,$(SRC)/vktri.c $(COMMON),-lgdi32 -luser32,-isystem $(VULKAN_INC)))
$(eval $(call prog,inputtest,inputtest32,$(SRC)/inputtest.c $(SRC)/sysinfo.c,-ldinput8 -ldxguid -lgdi32 -luser32,))

imports: all
	@for f in $(BIN)/*.exe; do \
	  printf '%-18s %s\n' "$$(basename $$f)" "$$($(OBJDUMP) -p $$f | awk '/DLL Name/ { if ($$3 ~ /^api-ms-win-crt-/) crt=1; else printf "%s ", $$3 } END { if (crt) printf "(ucrt api-ms-win-crt-*)" }')"; \
	done

spirv:
	$(GLSLANG) -V --vn tri_vert_spv -o $(SRC)/gen/tri_vert_spv.h $(SRC)/shaders/tri.vert
	$(GLSLANG) -V --vn tri_frag_spv -o $(SRC)/gen/tri_frag_spv.h $(SRC)/shaders/tri.frag

list:
	@echo $(X64:%=$(BIN)/%.exe) $(X86:%=$(BIN)/%.exe)

clean:
	rm -rf $(BIN)
