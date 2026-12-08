# LARP-Hybrid

LARP-Hybrid v13.0 is based on LarpCity 1.2.5-rc.1 for Windows x64.

- BCPack uses the DILIH/Foxhound AVX2 decoder on supported CPUs and reuses scratch memory.
- Protected DirectStorage reads validated cache hits directly into complete, previously unwritten transient buffers of at least 64 KiB.
- Best-fit texture allocation, XMA audio frame continuation across consecutive input buffers, and optional GPU selection through `LARP_D3D12_ADAPTER`.

Extract the Windows ZIP into a fresh folder, run `configure.cmd` to select the game and prepare runtime libraries, then launch `series-s.cmd` or `series-x.cmd`. Series S is the starting profile for 8 GB GPUs.

The release build compiled and recognized the supported game executable. The XMA split-frame test and three DirectStorage first-fill tests passed. Gameplay and FPS were not measured for this build.

Credits: [LarpCity](https://github.com/larpcity/larp), [DILIH](https://github.com/RicerBoy/DropItLikeItsHot), Foxhound/Texbirds and the contributors to [Hybrid v12](https://github.com/ancodctrl/LARP-Hybrid/releases/tag/v12.0).

Build locally with `build.ps1`. Modified engine sources are under `larp-src`.
