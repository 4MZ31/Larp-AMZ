# Setup, Quick Start & Save Migration Guide

> **Important:** This repository (**LarpCity**, `github.com/larpcity/larp`) contains **only** the open-source `larp.exe` compatibility layer (`GPL-3.0-or-later`). It contains **no** game files, assets, or proprietary SDK DLLs.

---

## 1. Prerequisites & Folder Layout

To run the game, you need **two things**:
1. **Your unpacked game folder** containing `game_scarlett_master.exe`, the `.rpf` archives (`appdata0.rpf`, `common.rpf`, `levels.rpf`, etc.), and `data\ttdb\graphics\ttdb_graphics.ttpf` (`34,411,776` bytes).
2. **The full Larp runtime folder** (which includes `configure.cmd`, `series-s.cmd`, `series-x.cmd`, `options.ini`, `bin\dlss\`, `bin\fsr\`, and `bin\shader-replace\`).

> [!WARNING]
> **Download a `...-FULL.zip` release package (not "Source code (zip)")!**
> Running `larp.exe` outside a `Larp\bin\` folder without `shader-replace\` will fail immediately with:
> `Error: no replacement shaders: none of these folders exists: ...\shader-replace`
> Download the **`...-FULL.zip`** for your channel from [**Releases**](https://github.com/larpcity/larp/releases/latest) for a first install, or extract **`...-UPDATE.zip`** over an existing `Larp\` folder to update without losing saves or caches.

Expected `Larp\` folder layout:
```text
Larp\
├── configure.cmd
├── series-s.cmd
├── series-x.cmd
├── options.ini
├── controls.ini          (optional — see docs/controls.example.ini)
├── game-dir.txt          (created by configure.cmd)
├── mods\                 (optional — drop .dll / .asi trainers here)
├── mfg\                  (optional — drop external winmm.dll / MFGUnlocker.dll here; also needs bin\streamline\ and LARP_MFG_UNLOCKER=1)
└── bin\
    ├── larp.exe          <-- replace this with the LarpCity release binary
    ├── launch.ps1
    ├── SDL3.dll          (optional — not in the package; for Switch Pro, 8BitDo and generic pads, see docs/controls-and-input.md §3)
    ├── dlss\               (DLSS; can also hold the Streamline DLLs)
    ├── streamline\         (optional — NVIDIA Streamline: sl.interposer.dll, sl.common.dll, sl.dlss_g.dll, sl.reflex.dll, sl.pcl.dll; needed by MFG Unlocker, also used when LARP_FG_BACKEND=streamline)
    ├── fsr\
    ├── mfg\                (optional — MFG Unlocker winmm.dll, alternative to Larp\mfg\)
    └── shader-replace\
```

---

## 2. Step-by-Step First Launch

### Step 1 — Point Larp to your game folder
Double-click **`configure.cmd`** inside your `Larp\` folder and select your unpacked game directory (the folder containing `game_scarlett_master.exe`). This writes `game-dir.txt`.

### Step 2 — Apply the NVIDIA Shader Heap Fix (NVIDIA GPUs only)
By default, NVIDIA's D3D12 driver limits the shader heap to **512 MiB**, which causes **`exit -2005270523` (`0x887A0005` Device Removed)** right after the loading screen.

With LarpCity's `larp.exe`, you **do not** need NVIDIA Profile Inspector. Open **Windows PowerShell as Administrator** and run **one** line (replace the path with your actual `Larp\bin\larp.exe` path):

- **For 12 GB+ VRAM cards** (RTX 3060 12GB, 3080 12GB, 3090, 4070+, 5070+, 5080, 5090):
  ```powershell
  & "C:\path\to\Larp\bin\larp.exe" nv-profile --mb 2048
  ```
- **For 8–10 GB VRAM cards** (RTX 3060 Ti, 3070, 3070 Ti, 3080 10GB, 4060, 4060 Ti 8GB):
  ```powershell
  & "C:\path\to\Larp\bin\larp.exe" nv-profile --mb 1024
  ```

*(You can check the current setting anytime without admin rights using `& "C:\path\to\Larp\bin\larp.exe" nv-profile`.)*

### Step 3 — Laptop / Dual-GPU Users: Dedicated GPU Selection
Since **v1.1.8 (#852)**, `larp.exe` automatically prefers high-performance hardware D3D12 adapters that support Enhanced Barriers and skips integrated GPUs that lack it. If your laptop still routes `larp.exe` to an iGPU (e.g., `exit -1073740791` / `WaterTarget`), also set it manually:
1. Open **Windows Settings > System > Display > Graphics**.
2. Click **Add desktop app** and select `Larp\bin\larp.exe`.
3. Set GPU preference to **High Performance** (your dedicated RTX / Radeon GPU).

### Optional DLSS 4.5 Super Resolution on Windows Radeon

On Windows Radeon, selecting DLSS lets this build load the native D3D12 engine from `bin/d4r-native/larp-d4r-sr.dll` (the upstream `nvngx.dll` with a distinct filename in the combined package). Older standalone installations can still use `bin/d4r-native/nvngx.dll`. Prepare the [Windows d4r package](https://github.com/countervolts/d4r-nightly/releases/tag/windows.11.30) with its upstream instructions and keep the contents of its prepared `d4r` folder together in `bin/d4r-native`. The two LARP launchers use the same provider.

For an RX 7800 XT, install the M and M-LDR engine packages for gfx1101, set `Model = M` under `[DLSS]` and `D4R_DX_NET = dxil` under `[Env]` in `bin/d4r-native/d4r.ini`. In the F10 Picture menu select DLSS and Performance. To generate one intermediate frame per rendered frame, select MVFG and 2x; use the LARP backend for this profile. Check `logs/play.log` for NGX initialization and `bin/d4r-native/d4r_nvngx.log` for the engine and model used during rendering.

### Neural rendering and frame generation on Radeon

The experimental Windows x64 path calls the [RedDuke 1.4.1 D3D12 runtime](https://github.com/RedDukeDev/dlss5-nr-amd-custom/releases/tag/1.4.1) directly. Place the complete upstream `OptiScaler/dlss5nr` directory at `bin/dlss5nr`, next to `larp.exe`. The runtime uses `nvngx_dlssnr.dll`, its translation cache for the GPU, and its own kernels. It runs neural rendering on the primary display plane before LARP generates intermediate frames and draws its menu.

Open F10 to enable neural rendering and adjust its internal resolution, strength, and network settings. The status shows whether the network has produced results. At 4K, a neural scale of 50% requests 1920 × 1080 inference. Under Picture, select the frame generator and multiplier. MVFG uses the game's motion vectors and depth. Selecting 2× requests one intermediate frame per rendered frame. F10 can also select DLSS 4.5 SR with model M. Both providers supply the inputs for MVFG. When MVFG is requested and FSR cannot initialize, an available Radeon DLSS provider can also serve a saved FSR selection. FSR frame generation requires the FidelityFX loader and frame generation provider in `bin/fsr` and availability on the selected GPU.

The Radeon build includes the [RedDuke resize fix](../tools/dlss5nr/README.md). A completed network is promoted before the next resize decision. Look for an increasing NR result count after a scale change. The local preset uses MVFG 3x (two intermediate frames) and retains the saved FSR Quality and 25% neural scale settings.

To try Intel XeSS Frame Generation, select Intel XeSS-FG and 2x in F10. Restart when prompted so LARP can create the Intel swap chain. On Radeon, Intel supports one generated frame per rendered frame. The package carries the unmodified XeSS-FG and XeLL DLLs from the [Intel XeSS SDK 3.0.2](https://github.com/intel/xess/releases/tag/v3.0.2) under `bin/xess`. LARP uses the Intel swap chain for the splash and enables timing markers once the proxy is ready. While XeSS-FG is requested, the log reports `XeSS-FG session` roughly every five seconds of presentation. Compare `interval_2x` with `interval_samples`. A cumulative `gaps_after_first_2x` of zero means every observed sample since the first confirmed double presentation also achieved 2x. Startup pass-through, single frames, inconclusive results and failed presentation setup are counted separately.

### Radeon v5 GPU timings

The v5 Windows launchers enable `LARP_GPU_STAGE_TIMES=1`. Both Series profiles target 60 rendered FPS at 2560 × 1440, with AMD FSR in Quality mode and Intel XeSS Frame Generation at 2×. F10 changes the graphics settings. Compare the same route with a warm cache when switching between Native and Quality.

During play, read `logs/play.log.err`. After a normal exit, the launcher merges it into `logs/play.log`. Search for `GPU stage timings` beside the frame-rate summary. Each graphics or compute row gives `render_ms_per_present`, `fsr_ms_per_present` and `capture_ms_per_present` in milliseconds per title present during the window. Render covers the remaining measured work in title command lists, including their barriers. Capture covers the copies of depth and motion vectors and their barriers. The queues can overlap. Check the dispatch, capture and list counts for coverage. A result of `n/a` means no usable measurement. GPU work can complete in the next reporting window.

The `xess_present_queue_ms` value is the mean over `confirmed_2x_samples`. It samples the graphics queue around the Intel proxy's Present call at most once every eight title frames. Only samples for which Intel confirmed a successful 2× presentation are accepted. This interval can include queue waits, pacing and other work submitted between the markers. The Intel SDK exposes no separate GPU timer for its interpolation kernels. Read this value alongside the existing `XeSS-FG session` counts.

### Radeon v6 render-pass timings

The v6 launchers enable `LARP_GPU_PASS_TIMES=1` alongside `LARP_GPU_STAGE_TIMES=1`. The output stays at 2560 × 1440 with FSR Quality and XeSS Frame Generation at 2×. For a comparison with v5, use the same launcher, save and prologue sequence. Align the 180 seconds on the first confirmed XeSS 2× presentation, as in the v4/v5 comparison.

Search the runtime log for `GPU render pass`. Each `GPU render pass` row carries its window, queue, rank, source, pass label, span count, raw GPU ticks and `ms_per_present`. Rows are sorted by cost. Their ticks, including remainder rows, sum to `render_ticks` in the matching `GPU render pass timings` summary. For a route average in milliseconds, weight each window's `ms_per_present` by its `title_presents` count. Include every measured window for that queue. Review the remainder rows and missing-list counts before interpreting an absent pass. Numbered phases use the title's phase table when available. Work outside a known phase can be identified by its graphics targets or compute program. Work without an attributable label is reported separately. A measured interval can include barriers or other commands before the next marker. Reporting these timings adds instrumentation, so compare the v6 frame rate to the v5 baseline when interpreting the profile.

### Radeon v7 lighting timings

Both v7 launchers also enable `LARP_GPU_LIGHTING_TIMES=1`. For the RX 7800 XT prologue benchmark, use the same Series X launcher, save and route as v6. Keep FSR Quality and XeSS 2× and align the 180-second interval on the first confirmed 2× presentation.

In the game log, find `GPU lighting timings` and the matching `GPU lighting breakdown` rows for the same queue and window. Rank the shader signatures by GPU ticks to locate the largest contributors to `phase 1: lighting`. The `accounted_ticks` field sums all rows, including the remainder, and should equal `lighting_ticks`. The detailed recorder uses the standard launcher with no active Tracy connection. Full card timing or a connected Tracy profiler uses the existing profiler markers. Each interval can include barriers or other GPU work between markers. A signature identifies a shader or shader combination. The log does not assign visual effects to these signatures.

### Radeon v8 lighting signature coverage

V8 tracks up to 4,096 distinct lighting signatures per queue and reporting window using the timestamps captured in v7. For the 180-second prologue comparison, use the same Series X launcher, save and route with FSR Quality and XeSS 2x.

Each window lists the 128 most expensive tracked signatures by total GPU ticks. A named row with `beyond_v7_cap=true` identifies work first seen after the first 128 distinct signatures. The summary field `beyond_v7_cap_ticks` counts all tracked time that would have gone into v7's `signature_capacity` on this run, including cheaper signatures combined in `ranked_tail`. This field overlaps the detail rows. For totals, sum the breakdown rows once and compare with `lighting_ticks`.

`ranked_tail` sums tracked signatures below the reporting cutoff. `signature_capacity` covers untracked signatures beyond 4,096. `marker_capacity` still reports time beyond v7's per-list marker budget. Use `tracked_signatures` and `reported_signatures` to see how many signatures were counted and how many appear individually.

### Radeon v9 lighting rectangle

The v8 prologue recorded 6,104 intervals for vertex `25ebc92075b62822` with pixel `48e74d16cbfa45e3` over 6,104 title presentations. The measured intervals averaged 0.537 ms per presentation on the RX 7800 XT. The captured containers name the programs `VS_TiledLighting_fdbb4ddc_Wrapped` and `TL_PS_NoDir_PBR_MATERIAL_STANDARD_42ad1e50_Wrapped`: the title's tiled-lighting path for its standard PBR material, variant `NoDir`. The recorded pipeline uses rectangle geometry, an EQUAL depth test and two unblended render targets (RGBA16_FLOAT and R32_UINT). The VS emits only clip-space position with W fixed at 1. The PS reads pixel position and resources and writes both outputs. The meaning of the integer output remains unknown.

V9 specializes LARP's generated rectangle geometry stage for the verified host bytecode of both shaders on native Windows AMD. It emits the same two triangles in the same order and uses the constant W during corner detection and position output. The original lighting VS and PS are used in both paths. To assemble the Windows package from source, compile LARP and run `packaging/windows-radeon/build-lighting-gs.ps1 -PackageDir <package>` to generate the companion shader in `bin`. If the companion shader is unavailable or refused, LARP tries the generic rectangle stage.

Use Series X, the same save and route, FSR Quality and XeSS 2x. Align the 180 seconds on the first confirmed 2x presentation. In the log, verify `lighting rectangle: unit-W GS active`. `GPU lighting pair context` and `GPU lighting pair bindings` show sampled draw geometry, targets and declared resource ranges. A base descriptor does not identify every dynamically selected texture. In `GPU lighting timings`, `pair_ticks`, `pair_spans` and `pair_ms_per_present` cover attributable intervals including signatures below the display cutoff. These fields overlap the lighting total. Compare complete graphics windows, weighted by title presentations, alongside rendered FPS, marker capacity, span counts and image quality.

### Radeon v10 indirect dispatch preparation

On native Windows AMD, V10 uses a one-thread compute shader to prepare the single indirect dispatch record that LARP splits into two. It retains the group-count limits, saturating per-list budget, scratch layout, counters and barrier before execution. If its pipeline cannot be created, the generic clamp is used.

For an A/B comparison with the same executable, run Series X normally, then repeat the same prologue with `series-x.cmd -GenericSplitClamp` (or use `series-s.cmd` for both passes). Keep FSR Quality and XeSS 2x. Align the 180 seconds on `first_2x`. Check `indirect split clamp: recorded` for `mode="single record"` or `mode="generic"`. The control run writes under `logs/generic-split-clamp`.

Compare rendered FPS and total GPU render time using `GPU stage timings` in complete graphics windows. The clamp executes before the next shader's timing marker, so the FinalGather shader row does not isolate its cost.

### Radeon v11 ScreenProbes ActivateRays

V11 uses the generic indirect dispatch clamp. On a Series X prologue run with the generic clamp in v10, `ScreenProbes ActivateRays` (`39f0e9aeb156a61c`) took about 0.501 ms GPU time per title presentation on the RX 7800 XT, with FSR Quality and XeSS 2x. Treat that figure as a prologue reference. For a full mission comparison, run the same mission from the same save with the same Series profile and presets. In a v10 control run, pass `-GenericSplitClamp` to the launcher.

V11 folds redundant unsigned offset caps only in this shader when compile-time bounds prove that the offset cannot exceed the cap. The translator fingerprint changed, so the first v11 launch regenerates translated shaders and can take longer. For comparable mission timings, start measurement after shader preparation has settled on each build.

For the v11 run, record the mission start and end. The line `ScreenProbes ActivateRays: host pipeline ready` records the effective DXIL fingerprint. With the verified RX 7800 XT configuration, the reference BLAKE3 is `dd4a041bb3325a8e889f34e78a949a089410ef98b1cc507c76c4dd38cc790602`. Use `activate_rays_ticks`, `activate_rays_spans` and `activate_rays_ms_per_present` in each `GPU lighting timings` record. The time is part of the lighting total and relies on the existing recorder's coverage. Compare complete graphics windows, weighted by `title_presents`. Also compare rendered FPS and total GPU render time for the same mission interval.

### Radeon v12 frame pacing and pipeline waits

The launchers write GPU timing reports to `logs/gpu-timings.log`. LARP hands the counters to a worker using a bounded queue. The worker sorts and writes the rows to its own file, away from presentation and the ordinary log writer. A restart initiated from the game writes to a separate `gpu-timings-restart-*.log` file in the same folder. The usual pipeline, frame and XeSS messages remain in `logs/play.log` after a normal exit, or `logs/play.log.err` during play.

For a long mission, note the start and end and use the same save, route, console profile, FSR Quality and XeSS 2x. In the GPU log, `Frame pacing: rolling minute` reports rendered FPS, 1% and 0.1% lows, and the longest interval between title presentations. Use the records with `complete_minute=true` for full coverage. The `GPU report window` line carries a UTC capture timestamp in Unix microseconds, the time the snapshot took on the presentation thread and the counters for delayed windows. A delayed window can be merged into the next snapshot. The `GPU report completed` line gives the time the worker spent producing it. The statistics measure title presentations and do not include generated frames.

On native Windows AMD, some previously warmed, non-lasting graphics pipelines can be claimed by the requesting thread during play. This removes a worker scheduling handoff for eligible pipelines. Pipeline creation can still take time, and the existing memory guard remains in effect. In `pipelines: live waits`, compare `warm_claims`, `warm_claim_max_us`, `worker_waits` and `worker_wait_max_us`. The two maximums report the longest observed wait in each path. The shader translation and PSO blob keys are unchanged. The warm startup manifest is regenerated for the new executable.

When a run of missing captures follows a confirmed 2x, look for `XeSS-FG: missing capture interval`. Its counters cover the span from one presentation boundary to the next. Zero `ffx_dispatch_calls` across the run means LARP saw no call to the intercepted FidelityFX dispatch entry point in that span. Compare calls with evaluations, captures recorded and captures published to locate losses. Video write-backs and game ticks provide context. A single-frame Intel warning includes the reset source and whether the presenter just re-enabled interpolation.

### Step 4 — Choose `series-s.cmd` or `series-x.cmd` by VRAM

| GPU VRAM | Recommended Launcher | Recommended `options.ini` | Recommended `F10` Menu Settings |
|---|---|---|---|
| **16–32 GB** (RTX 4080/4090/5070 Ti/5080/5090, RX 7900/9070 XT) | `series-x.cmd` | `stream_budget = default` | DLSS/FSR Quality, Frame Gen 2x–4x, Reflex On |
| **12 GB** (RTX 3060 12GB, 4070, 5070, RX 6700 XT / 9060 XT) | `series-s.cmd` *(or `series-x.cmd` w/ budget)* | `stream_budget = 3000` (if Series X) | DLSS/FSR Quality or Balanced, Frame Gen 2x |
| **8–10 GB** (RTX 3070, 3070 Ti, 3080 10GB, 4060 Ti 8GB) | **`series-s.cmd`** | `stream_budget = 2500` (8 GB cards: auto ≈2500 if unset) | DLSS Quality or Balanced, Frame Gen 2x, Texture Detail Default/-1 |
| **6 GB** (RTX 2060, 3060 Laptop, 4050 Laptop — *tight!*) | **`series-s.cmd`** | `stream_budget = 1500` | DLSS Performance, Texture Detail -2, close browsers/overlays |

> [!NOTE]
> **Do I always launch via `series-s.cmd` or `series-x.cmd`?**
> Yes! Do **not** double-click `larp.exe` directly — `series-s.cmd` and `series-x.cmd` set `LARP_CACHE_DIR`, `LARP_DATA_DIR`, `LARP_DLSS_PATH`, and `LARP_FSR_PATH`. You can right-click `series-s.cmd` or `series-x.cmd` and click **Send to > Desktop (create shortcut)** for one-click launching.
>
> **Prefer separate one-click launchers for KB+M, Xbox, and PlayStation gamepads?** See [docs/launchers/README.md](launchers/README.md) for pure-ASCII `.bat` templates with matching on-screen prompts (`keys` / `xbox` / `playstation` + DualSense adaptive triggers).

### Step 5 — Wait for Shader Precompilation at Startup!
On first launch (or after clearing `Larp\cache`), **all keyboard, mouse, and controller input is intentionally held** until the pipeline compilation counter at the top of the window reaches 100%. Once `play.log` prints:
```text
pipelines: every queued one is made, the title gets its input
```
your controller, keyboard, and mouse will immediately work!

Right after the counter reaches 100%, the title lands on its idle screen, which can look like a plain grey screen that waits for a **Start** press — that is expected, not a hang. Press **Enter** (keyboard) or **Start**/**A** (controller) to continue to the title menu.

---

## 3. Updating GPU Drivers, Moving the Cache, or Updating `larp.exe`

- **Driver updates (v1.1.7+):** Native Windows pipeline caches are automatically scoped by adapter, driver version, and PIX mode (`cache\pipelines\blobs-windows-v1-<adapter>-<driver>-plain`, PR #376), so driver updates safely create a fresh folder without colliding with old blobs. You can delete older driver folders (or the legacy `cache\pipelines\blobs\` folder) to reclaim ~6 GB of disk space.
- **Move pipeline cache to another drive (#512):** Set `LARP_PIPELINE_CACHE_DIR=D:\larp-pipelines` or add `pipeline_cache_dir = D:\larp-pipelines` in `data\7952987A\settings.ini`.
- **Faster first compilation on Windows:** Optionally run `2b-Optional-Defender-Exclusion-RunAsAdmin.bat` (included in Windows zips) to exclude `cache\pipelines` from real-time antivirus scans.
- **Deleting `Larp\cache` never touches your saves** — saves always live in `Larp\data\`.

---

## 4. Migrating Game Saves (Darner / VIctory / FoxHound ↔ Larp)

Saves are **100% compatible** across Darner, VIctory, FoxHound, and Larp because they all use the same Xbox save container format — **as long as you copy BOTH `saves` and `storage` into the exact folder level**:

1. **Close the game completely.**
2. Open your source save directory:
   - **Darner:** `%LOCALAPPDATA%\darner\data\7952987A\`
   - **VIctory / FoxHound:** `%LOCALAPPDATA%\victory\data\7952987A\`
3. Copy **both** the **`saves`** folder and the **`storage`** folder.
4. Paste both folders into the active data directory's `7952987A` folder:
   - **Bundled-launcher example** (`series-s.cmd` / `series-x.cmd`): `Larp\data\7952987A\saves\` and `Larp\data\7952987A\storage\`, because those launchers set `LARP_DATA_DIR` to the package's `data` folder.
   - **Custom launcher / custom data directory**: `<data_dir>\7952987A\saves\` and `<data_dir>\7952987A\storage\`, where `<data_dir>` is the effective `LARP_DATA_DIR` value. Run `larp.exe config` in the same environment to see it.



> [!IMPORTANT]
> If you only copy `saves` without `storage`, or accidentally create an extra nested folder (`Larp\data\7952987A\7952987A\saves`), the game will treat the profile as empty, start from scratch, and overwrite it! Always keep a backup copy first.

---

## 5. Using `larp` Inside AmericasLauncher (Optional)

Larp does not require an external launcher, but if you want to build and launch LarpCity from **AmericasLauncher** (credit to `u/xI_AM_AFRICAx`):

1. Close **AmericasLauncher**.
2. Open `<AmericasLauncher>\Data\runners.json` in Notepad.
3. Add a comma `,` after the last `}` entry before the closing `]`, and add:
   ```json
   {
     "id": "larp",
     "name": "LarpCity",
     "gitUrl": "https://github.com/larpcity/larp.git",
     "dependencies": [
       { "name": "Git", "wingetId": "Git.Git", "check": "command:git" },
       { "name": "Visual Studio Build Tools (C++)", "wingetId": "Microsoft.VisualStudio.2022.BuildTools", "check": "vsbuildtools" },
       { "name": "Rust (rustup)", "wingetId": "Rustlang.Rustup", "check": "command:rustup" }
     ],
     "buildCommands": [
       "cargo build --release -p larp"
     ],
     "exe": "target\\release\\larp.exe",
     "launchArgs": "run \"{gameExe}\" --execute",
     "notes": "LarpCity build of larp (github.com/larpcity/larp). Not CNF's original larp or another fork.",
     "recommended": {}
   }
   ```
4. To skip the intro video as the package's `series-x.cmd` / `series-s.cmd` do, end `launchArgs` with ` -- -skipToIIS`: `"launchArgs": "run \"{gameExe}\" --execute -- -skipToIIS"` (everything after `--` goes to the game). Leave it out to keep the intro.
5. Note that when launching outside `Larp\bin\`, you must also point `LARP_SHADER_REPLACE`, `LARP_DLSS_PATH`, and `LARP_FSR_PATH` to the folders from the Larp runtime package.

---

## 6. MFG Unlocker and Streamline DLSS Frame Generation

Use this when you want DLSS Frame Generation / Multi-Frame Generation through [MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) (typically on RTX 30-series cards), or the built-in unlocker on RTX 40/50. An external unlocker hooks NVIDIA Streamline, not larp's default NGX path. The Streamline backend was merged in #133; from v1.1.7 it is picked automatically for the unlocker when the files are there (#492, #438, #473).

Set this in `Larp\bin\launch.ps1` (or in the shell before `larp.exe run`), or turn on **Start → MFG Unlocker** in the `F10` menu:

```powershell
$env:LARP_MFG_UNLOCKER = '1'
```

You do not also have to set `LARP_FG_BACKEND=streamline`. If that variable is unset, and the Streamline DLLs plus an external unlocker DLL are found, larp picks the Streamline backend itself and logs `frame generation: Streamline backend picked for MFG Unlocker`. If a file is missing, the log names it and the folders searched, and the backend stays as it is (the default NGX path, which the unlocker does not hook). When Streamline is missing, the external unlocker DLL is also not loaded, so NGX does not fail with `0xBAD00001`. Setting `LARP_FG_BACKEND` yourself, including to `ngx`, always wins over that pick.

On RTX 40 Ada and RTX 50 Blackwell, `LARP_MFG_UNLOCKER=1` enables larp's built-in unlocker (`2x`–`6x`) when no external DLL is present; no `winmm.dll` is required then.

1. **Unlocker DLL (external).** With `LARP_MFG_UNLOCKER=1`, larp loads the first of these that exists, before the D3D12 device or Streamline starts. In each folder it looks for `winmm.dll`, then `MFGUnlocker.dll`:
   - `<exe dir>\mfg\` (for example `Larp\bin\mfg\`)
   - `<exe dir>\..\mfg\` (for example `Larp\mfg\`)
   - `%LOCALAPPDATA%\larp\mfg\`
   - `%LOCALAPPDATA%\larp\mfg-unlocker\`
   - `%LOCALAPPDATA%\darner\mfg\`
   - `%LOCALAPPDATA%\darner\mfg-unlocker\`
   - then `<exe dir>\winmm.dll` (beside `larp.exe`)

   Or set `LARP_MFG_UNLOCKER_DLL` to the full path of that DLL (this alone is enough; `LARP_MFG_UNLOCKER=1` is then not required). A `winmm.dll` beside `larp.exe` is also the delay-loaded proxy; if that file is already loaded, it is reused as the unlocker.

2. **Streamline DLLs (NVIDIA-signed).** Put all of these in one folder:
   `sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll`, and `nvngx_dlssg.dll`.

   The folder is `LARP_STREAMLINE_DIR` if that is set; otherwise the first of `<exe dir>\streamline`, `<exe dir>\dlss`, and `LARP_DLSS_PATH` that holds `sl.interposer.dll`. larp checks the Authenticode signature of `sl.interposer.dll` before loading it (`LARP_STREAMLINE_VERIFY=0` skips the check). Anything missing: a warning, and larp's plain present stays (the unlocker then typically stays on "Waiting for an active DLSS-G wrapper").

   The DLSS Super Resolution model (`nvngx_dlss.dll`) can stay in the usual `bin\dlss` folder even if Streamline is in `bin\streamline`: Streamline is also given that model folder as a plugin search path (#1080, #1250).

3. **In game.** In the `F10` menu, set the frame generator to DLSS and turn frame generation on. Then choose the multiplier in the **MFG Unlocker menu** (Backspace by default), not only in `F10`.

On some setups an external unlocker stays at 2x even when a higher multiplier is asked for — for example an RTX 30-series card when the title is not on NVIDIA's list. That cap comes from the unlocker / DLSS-G, not from a larp switch. On RTX 20/30, an external unlocker's NGX detours can also make larp's DLSS Super Resolution fail with `0xBAD00004` while Streamline frame generation still works (#818, #1080); a warning is logged.

`LARP_FG_BACKEND` also accepts `sl` as a synonym of `streamline`.
