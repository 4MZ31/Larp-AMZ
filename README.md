# Larp-AMZ 0.1.3

**[Download Larp-AMZ 0.1.3 for Windows x64](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.3/Larp-AMZ-v0.1.3-Windows-x64.zip)** · [Source code](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.3/Larp-AMZ-v0.1.3-source.zip) · [SHA-256 checksums](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.3/SHA256SUMS.txt)

**The benchmark now plays and scores the full recorded prologue, including the boat.** Leave the controls untouched until the game closes. The launcher shows the results automatically.

> **Stuck in prison?** If the character gets stuck against a wall or another obstacle, close the game. Wait for the launcher to report that the run stopped, then select **Run benchmark** again. Recorded inputs can fall out of sync depending on your PC hardware and actual frame rate (FPS). Discard the interrupted run.

## What changed since 0.1.2

- **Full replay.** A new 32,966-sample recording includes the final 56.68 seconds on the boat. The game closes at the recorded endpoint. The old manual handoff and 3 min 05 s timer are gone.
- **Prison and chase timing.** The replay follows three checkpoints, adjusts camera turns to the timing of controller polls and preserves button, trigger and stick transitions. A warning on the Benchmark page explains when to restart. Collisions and frame-time spikes can still change the route.
- **Borderless fullscreen.** Both Series X and Series S benchmarks use the selected monitor and keep the display mode for normal play unchanged.
- **Shared graphics caches.** The benchmark reuses the installation's compatible shaders and pipelines, including a custom pipeline directory. Saves, prepared images and DirectStorage data stay separate.
- **More useful results.** The launcher and console show cache reuse during startup and replay, with counts for shader translations and pipeline creations. These figures measure cache activity. They do not measure visual quality. When timing drifts, the report can show diagnostic measurements without awarding a score.
- **New comparison rules.** Only compare version 4 reports with `scope = prologue_with_boat`, `comparable = true`, matching recording hashes, console, profile type, settings and similar cache conditions. Older scores exclude the boat.

## Install or upgrade

1. Close the game and launcher. Back up your saves and extract the full Windows ZIP into a new writable directory. Supply your own game files.
2. To upgrade, copy `data`, `cache`, `game-dir.txt` and, if present, `launcher/profiles.ini` from your previous installation. Keep the new executables, scripts and configuration templates. Check the monitor and streaming budget after upgrading.
3. Open **LARP-AMZ.exe**. Select the game folder if prompted, choose **Series X** or **Series S** on **Home**, then select **Play** or **Benchmark**.

**Cache impact from 0.1.2 — NONE.** Keep compatible translations and pipeline blobs. If you have an existing catalog, select **Shaders and pipelines → Precompile** once to refresh the lookup table for the new executable. A different GPU, driver or new scene may require more work.

> **First-run caution.** On an empty catalog, experimental discovery offers to run the game up to the menu. A test PC restarted unexpectedly during discovery and separately during a build with the game closed. The cause remains unknown. We recommend declining discovery and selecting **Play** on a fresh install. Normal play records new pipelines.

## Run the benchmark

Install **Python 3.9 or later** and make sure `python.exe` is on PATH. Only the benchmark requires Python. Close other game sessions. On the **Benchmark** page, select **Check setup** to verify the installation without starting the game. Then select **Run benchmark**. Keep the launcher open.

The benchmark starts without mission saves and handles the opening menus automatically. Its preset requests 2560 × 1440, FSR Native, a 60 FPS cap and frame generation off. The source recording lasts about 18 minutes and 36 seconds. Loading, menus and checkpoint waits can change the total time.

When the game closes, review rendered FPS, lows, frame times, stalls, hardware usage and cache reuse. Use **Open report folder** for this run or **Previous runs** to browse the archives. **Not comparable** means that the run did not earn a score.

For the console workflow, use `benchmark.cmd -Check`, `benchmark.cmd` or `benchmark.cmd -SeriesS`. Reports are stored in `benchmarks/runs/<timestamp>/result.json`.

[Launcher guide](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.3/docs/launcher.md) · [Benchmark guide](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.3/packaging/windows-radeon/benchmark.md) · [Settings and compatibility](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.3/docs/launcher-settings.md) · [Pipeline preparation](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.3/docs/precompile.md) · [Changes since 0.1.2](https://github.com/4MZ31/Larp-AMZ/compare/v0.1.2...v0.1.3)

## Building from the tagged source

Use the Windows x64 MSVC toolchain pinned in `rust-toolchain.toml`. From the repository root in PowerShell, build the two applications separately.

```powershell
$env:CARGO_PROFILE_RELEASE_LTO = 'false'
$env:LARP_BUILD = 'v0.1.3'
cargo build --locked --release -j 1 -p larp
cargo build --locked --release -j 1 -p larp-launcher
```

The source archive includes the benchmark scripts, controller reference and timing data. The Windows ZIP supplies the runtime libraries and replacement shaders. To try your own build, place `target/release/LARP-AMZ.exe` at the root of a separate copy of the Windows package and `target/release/larp.exe` in its `bin` folder. The packaging script in `packaging/windows-radeon` can assemble an update or use the verified v0.0.8 Windows runtime as a base for a full package.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.3/README-upstream.md) · [GPL license](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.3/LICENSE)
