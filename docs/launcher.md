# LARP AMZ for Windows x64

## First launch

1. Extract the entire ZIP into a writable folder. Keep `LARP-AMZ.exe`, `bin`, `data` and the configuration files together. Supply your own game files.
2. Open **LARP-AMZ.exe** as a standard user. Select **Choose game folder** and point it to the folder containing `game_scarlett_master.exe`. To change it later, open **Diagnostics → Game folder**.
3. Choose **Series X** or **Series S**. The first selection initializes both consoles with the same settings. After that, each console keeps its own configuration. Both use the same `bin/larp.exe` and saved games.
4. Set the display, rendering and performance options. Hover over a row for help. Search by label or internal key. Settings marked **Experimental** may have no visible effect on some game versions.
5. Select **Play** to start immediately or **Prepare and play** to process known pipelines first. Automatic launch requires successful preparation with no missing entries. In-game button prompts depend on your input settings and controller.

> **First-run caution.** On an empty catalog, the launcher asks before starting the game for experimental pipeline discovery. A test PC restarted unexpectedly during discovery and again during a separate build with the game closed. The cause is unknown. We recommend declining discovery and selecting **Play**. Normal play records new pipelines as it encounters them.

## Run a benchmark

Choose **Series X** or **Series S** on **Home**, then open **Benchmark**. The benchmark requires Python 3.9 or later on your PATH. **Check setup** verifies the installation and the recorded route without starting the game.

To prepare known pipelines first, select **Shaders and pipelines → Precompile**. The benchmark automatically uses the installation's shader and pipeline caches, including the configured pipeline folder. It can add new entries. Save data, the benchmark preset, prepared images and DirectStorage stay separate.

Select **Run benchmark**. The launcher stays open, even when automatic closing is enabled for normal play. The benchmark uses the selected console, streaming budget, monitor, FSR frame generation version preference and texture precreation setting. It requests borderless fullscreen at a 60 FPS cap without changing the display mode for normal play. Leave the controls untouched. The score includes the recorded boat section. The game closes at the end of the recording.

> **If the character gets stuck in prison**, close the game and restart the benchmark. Your PC hardware and actual frame rate (FPS) can affect the timing of recorded inputs. Discard the interrupted run.

The results appear when the game closes. Review rendered FPS, lows, frame times, stalls, timing coverage and resource use. **Cache reuse** shows reused shader translations and pipeline creations as a fraction of requests during startup and replay. Missing samples appear as unavailable. **Open report folder** opens the current run under `benchmarks/runs`. The console commands in `benchmark.md` still work.

**Not comparable · No score** means the run finished but failed validation. For example, a delay after the prison walk can put the next action outside its timing tolerance. When the checkpoint and measurement checks pass, the launcher shows the observed numbers for diagnosis. These include the delay. Repeat the run before comparing builds. An interrupted replay or a missing report still produces an error.

## Controls

- Use the mouse or press Tab and Shift+Tab to move between controls. Arrow keys move focus. Enter activates a control. Page Up and Page Down switch sections. Escape returns home.
- On a Windows.Gaming.Input controller, use the D-pad, A and B, and the shoulder buttons. Some DualShock 4 and DualSense HID controllers also support the D-pad, Cross, Circle, L1 and R1. Text fields and the Windows file picker may require a keyboard or mouse. Physical controller support still needs testing.
- Closing the launcher during normal play leaves the game running. **Profiles** also lets you close the launcher automatically when the game starts. During pipeline preparation the launcher requests cancellation and waits for pending writes. If the optional d4r installer is running, let it finish.

## Profiles and settings

**Profiles** offers four presets. All keep the output resolution, select FSR, and turn off motion blur and frame generation. **Performance**, **Balanced**, **Quality** and **Maximum Quality** use the Performance, Balanced, Quality and Native FSR modes respectively. Performance also lowers texture detail by one level. The suggested preset is an estimate based on dedicated VRAM.

The launcher saves changes in `launcher/profiles.ini`. **Apply to F10**, pipeline preparation and normal launch update the engine files. F10 remains available while playing, except for values fixed by a command-line option or environment variable. Keep the launcher open to record the last configuration that exited with status zero. A normal exit does not establish rendering quality.

Name your profile and select **Save**. To replace it, load it, adjust your settings and select **Update**. **Export** writes only the settings to `launcher/profile-*.ini`. **Import** validates keys and values before applying the profile. **Reset** restores default settings. Game saves stay in `data`.

The [settings guide](launcher-settings.md) lists files, supported features and restrictions. FSR versions and DLSS presets are preferences. Check the play log for the active provider. **Diagnostics → Prepare d4r** runs the optional PowerShell installer in the background and verifies the download against its SHA-256 checksum. The d4r model provides super resolution only. The package excludes private models and local caches.

## Shaders and pipelines

**Verify** reads the referenced pipeline files and checks their integrity. **Precompile** reuses the manifest and compatible files. **Rebuild** recreates known pipelines and keeps unrelated caches intact. After cancellation, **Resume** reuses completed writes. The launcher shows a percentage only when it knows the total. The catalog grows during play as you encounter new scenes and effects. See the [preparation guide](precompile.md) for cache keys, interruption handling and the progress protocol.

## Diagnostics and fallback scripts

**Diagnostics** lists monitors, available component versions, memory and the driver. DXGI headroom is the process budget minus current usage at the time of detection. The report stays local in `launcher/diagnostic.txt`. Check `logs/precompile.log`, `logs/discovery.log`, `logs/d4r-install.log` and `logs/play.log` as needed. DRED defaults to off. DRED sessions use `diagnostics`. Sessions with texture precreation disabled use `logs-no-precreate`. Review the contents before sharing logs.

The scripts `series-x.cmd`, `series-s.cmd`, `configure.cmd` and `benchmark.cmd` remain available. Run only one game, pipeline preparation or benchmark at a time in each installation.

## Building the Windows package

Use the x64 MSVC Rust toolchain from `rust-toolchain.toml`. Run these commands from the source root. The script creates a new folder and refuses to overwrite an existing one. Omit `-RuntimeZip` to build an update only. To build a complete ZIP, provide the original Windows x64 v0.0.8 ZIP. The script verifies its checksum before using it.

```powershell
cargo test --locked -p larp-launcher
cargo test --locked --workspace
cargo check --locked --workspace --features diagnostics
cargo build --locked --release -p larp
cargo build --locked --release -p larp-launcher
.\packaging\windows-radeon\build-update.ps1 -PackageDir .\target\LARP-AMZ -RuntimeZip .\Larp-AMZ-v0.0.8-Windows-x64.zip
```

The launcher uses egui/eframe, Glow and Windows APIs. Rust draws the vector artwork. The interface takes inspiration from [unslop by Damir Sokolovsky](https://github.com/heydamir/unslop), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
