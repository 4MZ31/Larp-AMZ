# Larp-AMZ 0.2.6

**[Download Larp-AMZ 0.2.6 for Windows x64](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.2.6/Larp-AMZ-v0.2.6-Windows-x64.zip)** · [Source code](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.2.6/Larp-AMZ-v0.2.6-source.zip) · [SHA-256 checksums](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.2.6/SHA256SUMS.txt)

**Help test city performance on Radeon.** This Windows x64 preview focuses on frame pacing, texture streaming and hardware ray tracing. We would especially like reports from busy streets and longer drives after dark.

### What changed since 0.1.3

- Updated G-buffer decal processing and five ray-traced lighting shaders. Hardware ray tracing remains enabled.
- Improved reuse of fragmented geometry memory and existing space for small textures on native Radeon D3D12.
- Added safeguards around range allocator updates to address a suspected cause of long freezes.
- Added a **pacing** option under **Detailed GPU timings** to record frame intervals without detailed GPU probes. Leave it **on** for your first diagnostic run.

### What to expect

The changes were tested outside gameplay on an RX 7800 XT. **We have not confirmed a city FPS gain or visual parity in this build.** New pipelines can still cause stutters. First-run compilation time varies with hardware, drivers and scene. The download contains no game files, player data or prebuilt driver cache.

### Send feedback

[Open an issue](https://github.com/4MZ31/Larp-AMZ/issues/new) with **0.2.6**, CPU, GPU, driver, RAM, Windows version, Series X/S, resolution, upscaler and frame generation settings. Include whether this was a new install or an upgrade.

For a freeze, include the location, time of day in game, approximate clock time on your PC, duration and whether play resumed. For graphics issues, look at street markings, shadows, reflections and texture detail. For startup issues, report how long the pipeline screen took on the first and second launch.

Save your logs before relaunching. Share only relevant excerpts after removing personal paths and identifiers. Keep saves, memory dumps, caches and game files private.

## Install or upgrade

1. Close the game and launcher. Back up your saves and extract the full Windows ZIP into a new writable directory. Supply your own game files.
2. To upgrade, copy `data`, `cache`, `game-dir.txt` and, if present, `launcher/profiles.ini` from your previous installation. Keep the new executables, scripts and configuration templates. Check the monitor and streaming budget after upgrading.
3. Open **LARP-AMZ.exe**. Select the game folder if prompted, choose **Series X** or **Series S** on **Home**, then select **Play** or **Benchmark**.

**Cache impact from 0.1.3 is PARTIAL.** Six replacement shaders changed. Keep compatible translations and pipeline blobs. If you have an existing catalog, select **Shaders and pipelines → Precompile** once to refresh the lookup table for the new executable. A different GPU, driver or new scene may require more work.

> **First-run caution.** On an empty catalog, experimental discovery offers to run the game up to the menu. A test PC restarted unexpectedly during discovery and separately during a build with the game closed. The cause remains unknown. We recommend declining discovery and selecting **Play** on a fresh install. Normal play records new pipelines.

## Run the benchmark

Install **Python 3.9 or later** and make sure `python.exe` is on PATH. Only the benchmark requires Python. Close other game sessions. On the **Benchmark** page, select **Check setup** to verify the installation without starting the game. Then select **Run benchmark**. Keep the launcher open.

The benchmark starts without mission saves and handles the opening menus automatically. Its preset requests 2560 × 1440, FSR Native, a 60 FPS cap and frame generation off. The source recording lasts about 18 minutes and 36 seconds. Loading, menus and checkpoint waits can change the total time.

When the game closes, review rendered FPS, lows, frame times, stalls, hardware usage and cache reuse. Use **Open report folder** for this run or **Previous runs** to browse the archives. **Not comparable** means that the run did not earn a score.

For the console workflow, use `benchmark.cmd -Check`, `benchmark.cmd` or `benchmark.cmd -SeriesS`. Reports are stored in `benchmarks/runs/<timestamp>/result.json`.

[Launcher guide](https://github.com/4MZ31/Larp-AMZ/blob/v0.2.6/docs/launcher.md) · [Benchmark guide](https://github.com/4MZ31/Larp-AMZ/blob/v0.2.6/packaging/windows-radeon/benchmark.md) · [Settings and compatibility](https://github.com/4MZ31/Larp-AMZ/blob/v0.2.6/docs/launcher-settings.md) · [Pipeline preparation](https://github.com/4MZ31/Larp-AMZ/blob/v0.2.6/docs/precompile.md) · [Changes since 0.1.3](https://github.com/4MZ31/Larp-AMZ/compare/v0.1.3...v0.2.6)

## Building from the tagged source

Use the Windows x64 MSVC toolchain pinned in `rust-toolchain.toml`. From the repository root in PowerShell, build the two applications separately.

```powershell
$env:CARGO_PROFILE_RELEASE_LTO = 'false'
$env:LARP_BUILD = 'v0.2.6'
cargo build --locked --release -j 1 -p larp
cargo build --locked --release -j 1 -p larp-launcher
```

The source archive includes the benchmark scripts, controller reference and timing data. The Windows ZIP supplies the runtime libraries and replacement shaders. To try your own build, place `target/release/LARP-AMZ.exe` at the root of a separate copy of the Windows package and `target/release/larp.exe` in its `bin` folder. The packaging script in `packaging/windows-radeon` can assemble an update or use the verified v0.0.8 Windows runtime as a base for a full package.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](https://github.com/4MZ31/Larp-AMZ/blob/v0.2.6/README-upstream.md) · [GPL license](https://github.com/4MZ31/Larp-AMZ/blob/v0.2.6/LICENSE)
