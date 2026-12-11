# LARP for AMD Radeon

**[Download LARP v4 for Windows x64 (ZIP)](https://github.com/4MZ31/Larp-AMZ/releases/download/v1.2.4-amd-dlss45-beta.3/Larp-Radeon-XeSS2-v4-Windows-x64.zip)** · [v4 release notes](https://github.com/4MZ31/Larp-AMZ/releases/tag/v1.2.4-amd-dlss45-beta.3) · [SHA-256 checksum](https://github.com/4MZ31/Larp-AMZ/releases/download/v1.2.4-amd-dlss45-beta.3/SHA256SUMS.txt)

This experimental build ships with the FSR and XeSS Frame Generation preset used on a Radeon RX 7800 XT. The ZIP includes both the Series S and Series X launchers. DLSS 4.5 Super Resolution with model M is available as an optional upscaler through d4r.

## Launch the game

1. Download the Windows x64 ZIP above and extract it into a new folder you can write to.
2. Run `configure.cmd` from the extracted folder. At the prompt, enter the path to your own game folder containing `game_scarlett_master.exe` and press **Enter**.
3. Double-click **`series-s.cmd` for Series S** or **`series-x.cmd` for Series X**. Both use the same executable and graphics preset. The launcher selects which console the game sees.

The included FSR and XeSS components are ready on first launch. Press **F10** in game to change graphics settings. For later sessions, open either launcher directly.

## RX 7800 XT test preset

- **Picture:** 2560 × 1440, borderless, AMD FSR 4.1.2 in Native mode. Motion blur is off.
- **Frame rate:** 60 FPS game target, with Intel XeSS Frame Generation set to 2× (one intermediate frame per rendered frame when interpolation succeeds).
- **Display and overlay:** Windows monitor 1, new overlay style, panel in the top-right corner.
- **Neural rendering:** RedDuke is off. Its saved settings are 25% scale, one pass, Natural style and 75% skin structure.

XeSS produced intermediate frames on the RX 7800 XT. Some frames after the first successful interpolation were presented only once. To check your own session, close the game normally, open `logs/play.log` and search for `XeSS-FG session`. The `gaps_after_first_2x` counter records gaps after the first confirmed 2× result.

## Optional DLSS 4.5 model M

1. Run `preparer-d4r.cmd` from the extracted folder. It downloads the pinned d4r Windows installer, verifies its checksum and prepares model M for your GPU. Allow several GB of free space for the dependencies.
2. Start either launcher, press **F10**, and select **DLSS** as the upscaler.
3. After playing, open `bin/d4r-native/d4r_nvngx.log`. Look for an `engine frame` entry containing both `recorded on D3D12` and `preset M` to confirm that the model processed a frame.

The earlier beta 2 test recorded at least 600 model M frames on an RX 7800 XT with Windows driver 32.0.32029.2010, from 1920 × 1088 to 3840 × 2160. The v4 preset above uses FSR at native 1440p. [d4r Windows release](https://github.com/countervolts/d4r-nightly/releases/tag/windows.11.30)

## Source and build

The public source tree is based on LARP AMD revision `54ec3f6`. To compile that tree on Windows, use the toolchain specified in `rust-toolchain.toml` and run `cargo build --locked --release -p larp` from the repository root. To reproduce the v4 test configuration, use the packaged build linked above.

[Upstream LARP](https://github.com/larpcity/larp) · [Upstream documentation](README-upstream.md) · [License](LICENSE)
