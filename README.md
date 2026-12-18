# Larp-AMZ 0.1.2

**[Download Larp-AMZ 0.1.2 for Windows x64](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.2/Larp-AMZ-v0.1.2-Windows-x64.zip)** · [Source code](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.2/Larp-AMZ-v0.1.2-source.zip) · [SHA-256 checksums](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.2/SHA256SUMS.txt)

**Run the prologue benchmark from the launcher and review the results when the game closes.** Version 0.1.2 also switches the launcher, setup instructions, guides, benchmark messages and console summary to English.

## What changed since 0.1.1

- **Benchmark** is available on Home and in the sidebar. Choose **Series X** or **Series S** on Home, then open **Benchmark**. **Check setup** verifies the installation and the recorded route without starting the game.
- **Run benchmark** starts the same recorded prologue as `benchmark.cmd`. The launcher shows progress and waits for the game to close, even if you enabled automatic launcher closing for normal play.
- The **Prologue results** screen shows the console statistics, including average rendered FPS, 1%, 0.1% and 0.01% lows with sample counts, mean and peak frame times, stalls at 50, 100 and 500 ms, measured frames, duration, coverage and verified controller inputs. It also shows average and peak game CPU, GPU activity, local game VRAM and game RAM when available.
- **Open report folder** opens the exact run that produced the score. A rejected or incomplete run shows an error. Missing counters appear as unavailable. You can still browse older reports under **Previous runs**.
- The launcher always uses English, including setting descriptions, presets, compatibility warnings, diagnostics and error messages. The in-game menu defaults to English on a fresh install and has its own language setting. Older profiles using the removed language option migrate to English. User-defined names are preserved, with a suffix if a name conflicts with a built-in preset.
- The optional installer is now `prepare-d4r.cmd`, and its configuration is in `profiles/d4r.ini`. **Diagnostics → Prepare d4r** runs the same installer. Third-party license texts remain unchanged.

## Install or upgrade

1. Back up your saves. Extract the complete Windows x64 ZIP into a new writable directory. Supply your own game files.
2. With the game and launcher closed, copy `data`, `cache`, `game-dir.txt` and, if present, `launcher/profiles.ini` from your previous installation. Keep the new executables, scripts and configuration templates. Check your monitor and streaming budget after upgrading.
3. Open **`LARP-AMZ.exe`**. If prompted, select the folder containing `game_scarlett_master.exe`. Select **Series X** or **Series S** and click **Play**. **F10** opens settings and **F9** shows performance information.

**Shader and pipeline cache impact — NONE.** Keep your compatible cache. The first preparation pass rebuilds the executable-specific lookup table. A different GPU or driver can still require new pipelines.

> **First-run caution.** On an empty catalog, experimental discovery offers to run the game up to the menu. A test PC restarted unexpectedly during one such run and again during a separate build with the game closed. The cause is unknown. We recommend declining discovery and selecting **Play** on a fresh install. Normal play records new pipelines. **Verify** never starts the game.

## Running the benchmark

Install **Python 3.9 or later** and make sure `python.exe` is on PATH. The rest of the launcher does not need Python. Connect a controller, close other game sessions, open **Benchmark** and select **Run benchmark**.

Leave the controls untouched through the automatic menus and replay. Scoring stops before the first boat acceleration. **Take control at the boat and collect the three packages.** The game closes after 3 minutes and 5 seconds of manual play. That section is excluded from the score. You can minimize the launcher while the benchmark runs.

The benchmark uses separate saves and a separate cache. Its preset requests 2560 × 1440, FSR Native, a 60 FPS cap and frame generation off. The launcher passes the selected console, streaming budget, monitor, FSR frame generation version preference and texture precreation setting. Compare only version 3 reports with matching settings, similar cache conditions, `scope = prologue_before_boat` and `comparable = true`.

For the console workflow, use `benchmark.cmd -Check`, `benchmark.cmd` or `benchmark.cmd -SeriesS`. Reports are stored in `benchmarks/runs/<timestamp>/result.json`.

## Features introduced since v0.0.8

The native launcher provides separate console profiles, 176 settings, hardware checks, presets, profile import and export, in-game settings synchronization, diagnostic reports and optional d4r setup. Both console profiles use the same engine. The original `configure.cmd`, `series-x.cmd` and `series-s.cmd` scripts remain available.

**Shaders and pipelines** lets you verify, precompile, resume or rebuild known pipelines without running the game. **Prepare and play** starts the game after successful preparation. The launcher distinguishes intentional Radeon exclusions from missing work. Scenes the catalog has never encountered can still need compilation during play.

[Launcher guide](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.2/docs/launcher.md) · [Benchmark guide](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.2/packaging/windows-radeon/benchmark.md) · [Settings and compatibility](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.2/docs/launcher-settings.md) · [Pipeline preparation](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.2/docs/precompile.md) · [Changes since 0.1.1](https://github.com/4MZ31/Larp-AMZ/compare/v0.1.1...v0.1.2)

## Building from the tagged source

Use the Windows x64 MSVC toolchain pinned in `rust-toolchain.toml`. From the repository root in PowerShell, build the two applications separately.

```powershell
$env:CARGO_PROFILE_RELEASE_LTO = 'false'
$env:LARP_BUILD = 'v0.1.2'
cargo build --locked --release -j 1 -p larp
cargo build --locked --release -j 1 -p larp-launcher
```

The source archive includes the benchmark scripts, controller reference and timing data. The Windows ZIP supplies the runtime libraries and replacement shaders. To try your own build, place `target/release/LARP-AMZ.exe` at the root of a separate copy of the Windows package and `target/release/larp.exe` in its `bin` folder. The packaging script in `packaging/windows-radeon` can assemble an update or use the verified v0.0.8 Windows runtime as a base for a full package.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.2/README-upstream.md) · [GPL license](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.2/LICENSE)
