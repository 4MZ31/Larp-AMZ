# Larp-AMZ 0.1.1

**[Download Larp-AMZ 0.1.1 for Windows x64](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.1/Larp-AMZ-v0.1.1-Windows-x64.zip)** · [Source code](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.1/Larp-AMZ-v0.1.1-source.zip) · [SHA-256 checksums](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.1.1/SHA256SUMS.txt)

**Cache impact from v0.0.8 — NONE.** Keep your shader and pipeline caches. The new executable rebuilds its lookup table on the first preparation pass. Compatible cached data stays usable.

Larp-AMZ 0.1.1 adds a native Windows launcher, offline preparation for known shaders and pipelines, and a repeatable prologue benchmark. You can now configure both Series profiles and check the cache before starting the game.

## Getting started

1. Extract the **Windows x64 ZIP** into a new writable folder. Keep your previous installation and back up your saves. Supply your own game files.
2. Upgrading from v0.0.8? With the game closed, copy your old `data`, `cache` and `game-dir.txt` into the new installation **before opening the launcher**. Keep the new executables and scripts. Check the monitor and streaming budget if you customized `options.ini`.
3. Open **`LARP-AMZ.exe`**. The interface is in French. Choose **Choisir le dossier du jeu** (Select game folder) if prompted and point it to the directory containing `game_scarlett_master.exe`.
4. Select **Series X** or **Series S**. **Jouer** (Play) starts the game directly. With an existing catalog, **Préparer et jouer** (Prepare and play) processes known pipelines first. **F10** still opens settings and **F9** shows performance information.

> **First-run caution.** On an empty catalog, experimental discovery asks to run the game up to the menu. A test PC restarted unexpectedly during one such run and again during a separate build with the game closed. The cause is unknown. We recommend declining discovery and using **Jouer** on a fresh install. Normal play records the pipelines it encounters. **Vérifier** (Verify) never starts the game.

## What changed since v0.0.8

### One launcher for both Series profiles

- Switch between Series X and S without opening a console window. The home screen shows your GPU, active profile, output resolution, frame limit, upscaler, frame generation and cache status.
- Browse 176 settings across display, graphics, upscaling, frame generation, performance, input and diagnostics. The launcher checks the GPU, driver, VRAM budget, monitors, display modes and installed providers. Unavailable choices explain what is missing. Experimental game settings are marked **Essai**.
- Keep separate settings for each console. Choose Performance, Balanced, Quality or Maximum Quality, use a VRAM-based suggestion, or save your own profiles. Import, export, reset and restore settings from the last session that exited successfully while the launcher was open.
- Apply changes to the same files used by F10. The launcher reconciles later F10 edits with the correct console profile and preserves unrecognized settings and comments. You can close the launcher after starting the game or keep it open to track the session.
- Use the mouse, keyboard or a supported controller. Page Up and Page Down switch sections. On a controller, use the shoulder buttons, D-pad and confirm/back buttons. Folder selection and text entry may need a mouse or keyboard.

### Graphics and diagnostics before launch

- Choose a monitor, output size, window mode, render scale, FPS cap, texture detail, streaming budget, compilation workers and frame pacing. The bundled preset requests **2560 × 1440, FSR Native, 60 FPS, frame generation off and motion blur off**.
- Set separate FSR upscaling and frame-generation version preferences. DLSS preset requests and optional **DLSS 4.5 Super Resolution via d4r** remain available on compatible Radeon setups. **Diagnostics → Préparer d4r** downloads and verifies the optional installer. d4r supplies super resolution only. Frame generation, multipliers and latency features depend on the installed provider, GPU and driver.
- Check game files and dependencies, view installed component versions, open logs and export a local diagnostic report. DRED remains off by default. The fallback `configure.cmd`, `series-x.cmd`, `series-s.cmd` and `-NoMipPrecreate` comparison switch remain available.

- Public builds no longer embed the developer’s checkout path in the output safeguard. The engine still checks for a source-tree marker before writing game-derived files.

### Prepare known shaders and pipelines offline

Open **Shaders et pipelines** to check the catalog saved during play. The new `larp.exe precompile` command replays known graphics, compute and mesh pipelines on the selected GPU without running the game.

| Launcher action | What it does |
| --- | --- |
| **Vérifier** | Checks catalog coverage and validates cached pipeline files by format, size and BLAKE3 checksum. |
| **Précompiler** | Reuses compatible data and prepares missing work using the engine’s shader translator and Direct3D 12 workers. |
| **Annuler / Reprendre** | Stops scheduling new work, lets pending writes finish and reuses completed work on the next pass. |
| **Reconstruire** | Rebuilds known pipelines and replaces each cached file only after success. Saves and unrelated caches are preserved. |

Progress comes from the engine. It shows translations, compilations, reused entries, unresolved items and elapsed time. The launcher estimates time remaining only when it has a total and measured progress. Intentional Radeon glass-prepass exclusions appear separately, so they no longer block automatic launch. Missing entries, failed preparation and cancellation still prevent it.

A new scene or effect can introduce pipelines the catalog has never seen. A driver or adapter change may also require new pipeline data. There is no need to delete the entire cache.

### Repeatable prologue benchmark

- Run `benchmark.cmd -Check` to validate the setup without starting the game. The benchmark requires **Python 3.9 or newer** on the `python` command. The graphical launcher does not need Python.
- Run `benchmark.cmd` for Series X or `benchmark.cmd -SeriesS` for Series S. The benchmark starts with a fresh profile, navigates the initial menus and replays a timed controller sequence. It checks progression at three points and rejects runs that drift too far.
- Scoring ends just before the first boat acceleration. Take over with a controller for the remaining **3 minutes and 5 seconds**. This manual section is excluded from the score. The game then closes automatically.
- Find the report under `benchmarks/runs/<timestamp>/result.json`. It includes rendered FPS, frame times, 1%, 0.1% and 0.01% lows, stalls of at least 50, 100 and 500 ms, plus CPU, GPU, RAM and VRAM samples when available. Coverage checks prevent incomplete measurements from becoming scores.
- The benchmark uses its own saves and cache. Compare runs with identical settings, matching cache conditions, report version 3, `scope = prologue_before_boat` and `comparable = true`.

## Validation and limits

On a Radeon RX 7800 XT, the development build processed a previously recorded catalog of **83,908 entries**. It reused **83,902** pipelines, reported **6** intentional driver-protection exclusions and left **0** unresolved. A separate 96-entry test caught one damaged file. After an interrupted first pass, the next pass reused 64 entries and created the remaining 32.

These are offline cache checks. Gameplay performance, visual parity, physical controller support and the complete first-run path still need broader testing. No FPS improvement is claimed.

[Settings and compatibility](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.1/docs/launcher-settings.md) · [Pipeline preparation](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.1/docs/precompile.md) · [Launcher guide in French](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.1/docs/launcher.md) · [Benchmark guide in French](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.1/packaging/windows-radeon/benchmark.md) · [Full changes since v0.0.8](https://github.com/4MZ31/Larp-AMZ/compare/v0.0.8...v0.1.1)

## Building from the tagged source

Use the Windows x64 MSVC toolchain pinned in `rust-toolchain.toml`. From the repository root in PowerShell, build the two applications separately.

```powershell
$env:CARGO_PROFILE_RELEASE_LTO = 'false'
$env:LARP_BUILD = 'v0.1.1'
cargo build --locked --release -j 1 -p larp
cargo build --locked --release -j 1 -p larp-launcher
```

The source archive includes the benchmark scripts, controller reference and timing data. The Windows ZIP supplies the runtime libraries and replacement shaders. To try your own build, place `target/release/LARP-AMZ.exe` at the root of a separate copy of the Windows package and `target/release/larp.exe` in its `bin` folder. The packaging script in `packaging/windows-radeon` can assemble an update or use the verified v0.0.8 Windows runtime as a base for a full package.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.1/README-upstream.md) · [GPL license](https://github.com/4MZ31/Larp-AMZ/blob/v0.1.1/LICENSE)
