# Larp-AMZ for AMD Radeon

[Download v0.0.7 for Windows x64](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.7/Larp-AMZ-v0.0.7-Windows-x64.zip) · [Release notes](https://github.com/4MZ31/Larp-AMZ/releases/tag/v0.0.7) · [SHA-256 checksums](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.7/SHA256SUMS.txt) · [Source ZIP](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.7/Larp-AMZ-v0.0.7-source.zip)

Larp-AMZ is a Windows x64 build of the LARP compatibility layer for AMD Radeon. The **v0.0.7 preview** brings Radeon v17 to the public branch. It targets short stalls during streaming and adds a native-resolution benchmark preset. Performance and stability still need in-game testing.

## Play with the included preset

1. Download the **Windows x64** ZIP and extract it to a new writable folder. Open the extracted `Larp-AMZ v0.0.7` folder. Keep your previous installation and saves separate. You need your own game files.
2. Run `configure.cmd` and select the folder containing `game_scarlett_master.exe`.
3. Start `series-s.cmd` for Series S or `series-x.cmd` for Series X. Both launchers use the same executable. The first launch may take longer while shaders and pipelines are prepared.
4. Use **F10** for graphics settings and **F9** for performance information.

The preset requests FSR 4.1.2 Native at 2560 x 1440, a 60 FPS target, frame generation off and motion blur off. The launchers request Windows display 1. Set `display_monitor = default` in `options.ini` for automatic placement. Check the active render size and FSR backend in the log before benchmarking.

## Help investigate stutters

The runtime can reuse system memory when several threads request buffers together. On Windows Radeon systems with enough free memory, a slow pipeline reload can trigger preparation of related variants. Texture diagnostics separate local work from time spent resolving another producer’s requests. Lighting profiling reuses matching labels without changing shader math.

Warm up the route once, then repeat it with the same Series profile and graphics settings. Record your GPU, driver, session length and the time of any visible stutter. Exit normally and save the logs before restarting. Review files for personal information before sharing excerpts. Use the [route comparison tool](tools/frame-report/routes.md) with `--no-fg` for both runs.

- `logs/gpu-timings.log` reports frame intervals, rolling 1% and 0.1% lows, transfers, queue waits and GPU spans. The lows use rendered frames. Check `complete_minute=true` before comparing them.
- The launcher writes standard error to `logs/play.log.err` while the game runs. After exit it appends the contents to `logs/play.log` and removes the separate file on success. If both remain, keep both. See [Reading frame pacing reports](packaging/windows-radeon/frame-pacing.md).

## Optional DLSS 4.5 model M

1. Run `preparer-d4r.cmd` from the extracted folder. It downloads the pinned d4r Windows installer, verifies its checksum and prepares model M for your GPU. Allow several GB of free space for the dependencies.
2. Start either launcher, press **F10**, and select **DLSS** as the upscaler.
3. After playing, open `bin/d4r-native/d4r_nvngx.log`. Look for an `engine frame` entry containing both `recorded on D3D12` and `preset M` to confirm that the model processed a frame.

## Build from source

Use the [v0.0.7 source tree](https://github.com/4MZ31/Larp-AMZ/tree/v0.0.7) and the Rust toolchain pinned in `rust-toolchain.toml`. From the repository root in PowerShell, run

```powershell
$env:CARGO_PROFILE_RELEASE_LTO = 'false'
cargo build --locked --release -j 2 -p larp
```

The source archive contains code and packaging scripts. The Windows ZIP supplies the runtime dependencies. To try your build, copy `target/release/larp.exe` into `bin` in a separate copy of the extracted Windows package. To rebuild the geometry shader, run `packaging/windows-radeon/build-lighting-gs.ps1 -PackageDir <package-folder>` with the Windows SDK compiler specified in the script.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](README-upstream.md) · [License](LICENSE)
