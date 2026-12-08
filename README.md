# LARP-Hybrid

LARP-Hybrid v14.0-rc.1 combines the v13.0 base (LarpCity 1.2.5-rc.1 + DILIH) with selected fixes from DelusionFix 1.7.0, community contributions, and LarpCity 1.2.6-rc.1.

### What's changed

- **Performance and memory:** audio decoder and scratch-buffer reuse, loop-invariant shader optimization, streaming-budget controls, texture allocation and WDDM residency improvements, and single-unit release code generation.
- **Stability:** fence lifetime, descriptor handling, packed acceleration-structure indices, DRED diagnostics, PE section bounds, TLS replay, and local-file/path safety fixes.
- **Rendering:** additional F10 resolution scales, weather correction, optional DLSS crop correction, tint correction, RT sanitization, wave32 destination-read and ISA accuracy fixes.
- **Audio and input:** spatial audio recovery when endpoint initialization fails, flight input isolation, and improved diagnostics.
- **Privacy:** profile-path redaction in exported logs.

### Installation

1. Extract the Windows x64 archive into a fresh folder.
2. Run `configure.cmd` to select your own game directory and install runtime libraries.
3. Launch `series-s.cmd` or `series-x.cmd`. Series S is the recommended starting profile for 8 GB GPUs.

The optional experimental switches retain their donor defaults. Weather correction is enabled by default. The shader translator changed, so existing translated shader/pipeline caches may need to be regenerated; do not mix cached translations across incompatible builds. No game files or personal saves are included.

### Validation

RC31 passed all 22 targeted tests, the workspace diagnostics check, and a Windows x64 release build. Earlier integration stages also passed targeted native RTX 3070, Core Audio and shader-cache tests. All 174 compiled replacement shaders were preserved byte-for-byte across the final build. Tested on Ryzen 9 5900X, RTX 3070 8 GB and 32 GB RAM (Windows 11).

This is a release candidate. Full gameplay, visual comparisons, and performance measurements are still pending. No FPS improvement is claimed.

### Credits

[LarpCity](https://github.com/larpcity/larp), [DelusionFix](https://github.com/DelusionalWizard/DelusionFix), [DILIH](https://github.com/RicerBoy/DropItLikeItsHot), Foxhound/Texbirds, [Nerr](https://git.gtahub.st/RazoR/larp-src_nerr), [Lowtide](https://github.com/lowtidev/Lowtide), and the upstream contributors. See the included source and license.

Build locally with `build.ps1`. Modified engine sources are under `larp-src`.
