# LARP-Hybrid

A community build combining fixes and optimizations from multiple LARP forks. Focused on stability, frametimes, streaming, memory management and rendering.

## Getting started

1. Download the Windows ZIP from [Releases](https://github.com/ancodctrl/LARP-Hybrid/releases).
2. Extract everything into a new folder.
3. Run configure.cmd and select your game directory.
4. Launch series-s.cmd or series-x.cmd.

Series S is recommended as a starting point for 8 GB GPUs. Let pipeline compilation finish.

F9 opens performance statistics. F10 opens graphics settings.

## Optional optimizations

- series-s-f16.cmd: native F16 shader conversions.
- series-s-memory-saver.cmd: more aggressive inactive memory cleanup.

These are isolated for easier troubleshooting. Both passed automated tests but need broader gameplay validation. F16 may require shader recompilation.

The regular launchers already include all core improvements.

## Improvements

- DLSS input validation.
- Audio and asynchronous operation fixes.
- VRAM and streaming improvements.
- BCPack scratch-buffer reuse.
- Driver shader-cache scan limits.
- Best-fit texture allocation.
- DirectStorage buffer reuse and protected direct reads.
- Selected shader and rendering fixes.

## Validation

440 tests passed, 0 failed, 30 ignored.

DirectStorage replay verified 6,786 records and 743,550,976 bytes.

Hybrid 10 completed the prologue smoothly on a Ryzen 9 5900X and RTX 3070. Hybrid 12 needs broader gameplay validation.

No universal FPS improvement is claimed.

## Source

Complete modified sources, available patches and original documentation are included.

See UPSTREAM-README.md for build requirements and instructions. The original historical notes are retained for transparency.

## Credits

- [VIctory](https://github.com/Marvisak/VIctory)
- [LARP CNF](https://github.com/larpcity/larp)
- [DelusionFix](https://github.com/DelusionalWizard/DelusionFix)
- [DILIH](https://github.com/RicerBoy/DropItLikeItsHot)
- [Nerr](https://git.gtahub.st/RazoR/larp-src_nerr)
- [Lowtide](https://github.com/lowtidev/Lowtide)

Credit to all upstream developers and contributors.

Just sharing the work. Feel free to build on it.

GPL-3.0-or-later. Original third-party licenses apply.

Unofficial project. No game files included. Requires your own legally obtained game files.