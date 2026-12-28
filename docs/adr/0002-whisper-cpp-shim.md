# ADR 2: whisper.cpp through a C shim

Status: accepted

whisper.cpp is pinned to v1.9.6 (`96ec4d98`) and linked statically. A C file of about 60
lines (`crates/voxrilo-asr/shim.c`) exposes the few functions needed. Its large
parameter structs, which change between releases, never cross into Rust. This also
removes the need for bindgen and libclang.

- **CPU baseline is AVX2** (Intel since 2013, AMD since 2015), checked before a model
  loads. Building ggml's CPU variants as separate DLLs would support older processors and
  use AVX-512 where present, at the cost of shipping several DLLs. Deferred until measured.
- **Vulkan for graphics cards**, because one backend covers all makers without a runtime to
  install. Only dedicated cards are used. `vulkan-1.dll` is loaded on demand, so computers
  without it still start. Errors on the card are caught in the shim and the sentence is
  recognized again on the processor. A crash inside the driver would still end Voxrilo.
- The `cmake` crate replaces CMake's Release flags and drops `/O2`. The build script sets
  them explicitly. Without this, recognition works but is many times slower.
