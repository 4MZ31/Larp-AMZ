# Larp-AMZ for AMD Radeon

[Download v0.0.4 for Windows x64](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.4/Larp-AMZ-v0.0.4-Windows-x64.zip) · [Release notes](https://github.com/4MZ31/Larp-AMZ/releases/tag/v0.0.4) · [SHA-256 checksum](https://github.com/4MZ31/Larp-AMZ/releases/download/v0.0.4/SHA256SUMS.txt)

Larp-AMZ is a Windows x64 build of the LARP compatibility layer with Series S and Series X profiles. The v0.0.4 package includes the Radeon v9 tiled-lighting diagnostics and the graphics preset used on the RX 7800 XT.

## Run the game

1. Extract the complete ZIP into a new writable folder.
2. Run `configure.cmd` and enter the folder containing your own `game_scarlett_master.exe`.
3. Run `series-s.cmd` for Series S or `series-x.cmd` for Series X. Both launchers use the same executable. Press **F10** in game to change graphics settings.

## Radeon preset and benchmark

The included preset uses FSR 4.1.2 Quality at 2560 × 1440, a 60 FPS game target and XeSS Frame Generation at 2×. The preset requests Windows display 3. Set `display_monitor = default` in `options.ini` for automatic placement.

On a Radeon RX 7800 XT, the specialized unit-W geometry shader was active during a three-minute prologue run. The lighting pair took 0.53693 ms per game presentation, compared with 0.53707 ms in v8. Rendered FPS averaged 35.76 and 35.67, respectively. A single run per build did not establish a repeatable gain.

## Optional DLSS 4.5 model M

1. Run `preparer-d4r.cmd` from the extracted folder. It downloads the pinned d4r Windows installer, verifies its checksum and prepares model M for your GPU. Allow several GB of free space for the dependencies.
2. Start either launcher, press **F10**, and select **DLSS** as the upscaler.
3. After playing, open `bin/d4r-native/d4r_nvngx.log`. Look for an `engine frame` entry containing both `recorded on D3D12` and `preset M` to confirm that the model processed a frame.

The earlier beta 2 test recorded at least 600 model M frames on an RX 7800 XT with Windows driver 32.0.32029.2010, from 1920 × 1088 to 3840 × 2160. The v0.0.4 preset uses FSR Quality at 1440p. [d4r Windows release](https://github.com/countervolts/d4r-nightly/releases/tag/windows.11.30)

## Build from source

Use the Rust toolchain specified in `rust-toolchain.toml`. From the repository root, run `cargo build --locked --release -p larp` on Windows. The public tag `v0.0.4` contains the source for this release. To assemble the geometry shader alongside the executable, run `packaging/windows-radeon/build-lighting-gs.ps1 -PackageDir <package-folder>` with the Windows SDK compiler specified in the script.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](README-upstream.md) · [License](LICENSE)
