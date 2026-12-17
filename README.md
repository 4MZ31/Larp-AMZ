# Larp-AMZ for AMD Radeon

[Download v0.0.8 for Windows x64](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.8/Larp-AMZ-v0.0.8-Windows-x64.zip) · [Release notes](https://github.com/4MZ31/Larp-AMZ/releases/tag/v0.0.8) · [SHA-256 checksums](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.8/SHA256SUMS.txt) · [Source ZIP](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.8/Larp-AMZ-v0.0.8-source.zip)

Larp-AMZ is a Windows x64 build of the LARP compatibility layer for AMD Radeon. The **v0.0.8 preview (Radeon v19)** tests a change to texture streaming. Storage workers can create textures while preparing uploads, leaving fewer allocations for the thread that submits graphics commands. The effect on gameplay still needs testing.

## Play with the included preset

1. Download the **Windows x64** ZIP and extract it to a new writable folder. Open the extracted `Larp-AMZ v0.0.8` folder. Keep your previous installation and saves separate. You need your own game files.
2. Run `configure.cmd` and select the folder containing `game_scarlett_master.exe`.
3. Start `series-s.cmd` for Series S or `series-x.cmd` for Series X. Both launchers use the same executable. The first launch may take longer while shaders and pipelines are prepared.
4. Use **F10** for graphics settings and **F9** for performance information.

The preset requests FSR 4.1.2 Native at 2560 x 1440, a 60 FPS target, frame generation off and motion blur off. The launchers request Windows display 1. Set `display_monitor = default` in `options.ini` for automatic placement. Check the active render size and FSR backend in the log before benchmarking.

## Help investigate stutters

On native Windows Radeon, the default path tries to create streamed textures after their data is ready and the memory budget allows it. If early creation fails, the normal path can try again. Both modes also share the v18 improvement for simultaneous requests for upload memory.

Compare `.\series-x.cmd` with `.\series-x.cmd -NoMipPrecreate` in PowerShell. Use `series-s.cmd` for both runs if you play on Series S. The switch disables early placement for one run and writes to `logs-no-precreate/`. The default run writes to `logs/`. Both modes use the same local cache and settings.

Warm up the route once, then alternate modes on the same save with the same camera and graphics settings. Record your GPU, driver, session length and the time of any stutter, missing texture or unexpected pop-in. Exit normally and save each log folder before repeating that mode. Review files for personal information before sharing excerpts. Use the [route comparison tool](tools/frame-report/routes.md) with `--no-fg` for both runs.

- In each folder, `gpu-timings.log` reports frame intervals, rolling 1% and 0.1% lows, transfers, queue waits and GPU spans. Compare `Mip precreation` with `Mip recording peak` and check `complete_minute=true` before comparing lows.
- The launcher writes standard error to `play.log.err` while the game runs. After exit it appends the contents to `play.log` and removes the separate file on success. If both remain, keep both. See [Reading frame pacing reports](packaging/windows-radeon/frame-pacing.md).

## Optional DLSS 4.5 model M

1. Run `preparer-d4r.cmd` from the extracted folder. It downloads the pinned d4r Windows installer, verifies its checksum and prepares model M for your GPU. Allow several GB of free space for the dependencies.
2. Start either launcher, press **F10**, and select **DLSS** as the upscaler.
3. After playing, open `bin/d4r-native/d4r_nvngx.log`. Look for an `engine frame` entry containing both `recorded on D3D12` and `preset M` to confirm that the model processed a frame.

## Build from source

Use the [v0.0.8 source tree](https://github.com/4MZ31/Larp-AMZ/tree/v0.0.8) and the Rust toolchain pinned in `rust-toolchain.toml`. From the repository root in PowerShell, run

```powershell
$env:CARGO_PROFILE_RELEASE_LTO = 'false'
cargo build --locked --release -j 2 -p larp
```

The source archive contains code and packaging scripts. The Windows ZIP supplies the runtime dependencies. To try your build, copy `target/release/larp.exe` into `bin` in a separate copy of the extracted Windows package. To rebuild the geometry shader, run `packaging/windows-radeon/build-lighting-gs.ps1 -PackageDir <package-folder>` with the Windows SDK compiler specified in the script.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](README-upstream.md) · [License](LICENSE)
