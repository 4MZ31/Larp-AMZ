# Preparing shaders and pipelines on Windows

Run these commands from the installed package with the same environment as the game. The launcher sets the cache and data paths. A shell must set them explicitly to use that installation's files.

```powershell
$env:LARP_CACHE_DIR = Join-Path $PWD 'cache'
$env:LARP_DATA_DIR = Join-Path $PWD 'data'
$title = Join-Path (Get-Content .\game-dir.txt -First 1) 'game_scarlett_master.exe'
.\bin\larp.exe precompile $title --console series-x --verify
.\bin\larp.exe precompile $title --console series-x
```

## What is prepared

The game records pipeline descriptions, shader containers and requested quad-mask variants in its pipeline cache. The catalog can grow after reaching the menu, entering a world or visiting new scenes. Both consoles share it. A console or budget switch does not substitute for discovering the game's actual pipelines.

- **Precompile** loads the catalog, initializes the adapter selected by the engine and checks the current warm manifest and blob files. A manifest hit uses the normal fast existence and minimum-size test. Missing entries go through the engine workers with the usual translator, replacement shaders, D3D12 graphics, compute and mesh pipelines, driver guards and disk writer. No game image, game window, swap chain or mod is needed for this replay.
- **Verify** adds `--verify`. It reads each referenced blob and checks the tag, length and BLAKE3 checksum. This can read many gigabytes. For a populated catalog, verification requires the warm manifest to be enabled and its identity available. A recipe without a compatible manifest entry is unverified even if a reusable blob exists. Verification cannot guarantee that the driver will accept a blob. An actual load performs that check and retries rejected data. Shader translations are decoded and repaired when needed by compilation.
- **Rebuild** adds `--rebuild`. Known pipelines bypass the old blob and the fast manifest shortcut. Successful compiles replace the corresponding file atomically. Existing recipes, unrelated blobs, driver caches, valid shader translations and user data remain in place. Use this after a checksum failure, which the fast presence check can miss.
- **First use** reports `empty` when no reproducible recipe is available. To discover the menu's initial batch, the launcher can run `run <exe> --execute --prep-progress --console series-x` with `LARP_PRELOAD=1` only for that child process. This executes the game, opens its window and exits after the initial menu hold. It requires the same prerequisites as playing. If you prefer to skip experimental discovery, select **Play** to populate the catalog during normal gameplay. Only a game run can discover later world and draw-dependent variants.

The cache location follows [the engine settings](environment-variables.md), including `LARP_PIPELINE_CACHE_DIR` and the layer's `pipeline_cache_dir`. A disk cache requires a known native adapter, driver and PIX mode. Disabling disk blobs or missing that identity prevents a durable offline build. The warm manifest also depends on the executable, translator settings, D3D12 modules, replacements and environment. A manifest miss does not discard translations or compatible PSO blobs. Ordinary play still creates live device objects and may compile newly observed pipelines.

## Benchmark reuse

The benchmark passes `run --graphics-cache-from <installation>` for both setup checks and playback. Only the shader folder and pipeline folder come from that installation. The engine reads the installation's `pipeline_cache_dir` using the same settings reader and fallback as normal play. An explicit installation takes precedence over an inherited pipeline directory. The benchmark keeps its own profile, saves, image cache and DirectStorage cache.

Keep shared cache folders outside player data, the active benchmark session and archived runs. The benchmark rejects these locations, including paths that reach them through a junction.

Pipeline lookup ignores session-specific paths, controller overrides and benchmark telemetry. It still checks the effective blob directory, GPU, driver, PIX mode, executable, translation settings, replacements and D3D12 runtime. **Precompile** once after changing executables to refresh the lookup table. A successful setup check confirms paths and loading. It does not measure reuse or start the game.

## Progress and interruption

The child writes flushed lines on standard output. Ignore other lines, capture standard error separately and require both a terminal event and process status zero. A nonzero status indicates failure even if progress had reached the last recipe.

```
LARP_PREP_V2 phase done total shaders_compiled shaders_reused pipelines_compiled pipelines_reused missing amd_excluded
```

- Phases are `scan`, `build`, `flush`, `done`, `empty` and `cancelled`. Only the last three are terminal. An unknown total is zero. An estimate is meaningful only during a phase with a known total and measured progress.
- The final counter counts recipes intentionally excluded by the Radeon glass prepass crash workaround. They have no blob and count as processed, never as compiled, reused or missing. Other failures remain unconfirmed. The launcher also reads V1 messages without this counter. Automatic play requires a complete nonempty catalog, zero missing entries and a successful child exit.
- Done counts processed recipes. Shader counters come from translator cache misses and hits. A compatible blob can bypass translation entirely. Pipeline counters distinguish new compilations from driver loads and disk hits, including checksum hits during verification. Missing counts unresolved or unverified recipes and incomplete catalog files. Unsupported or intentionally excluded recipes can remain after a successful pass.
- Write `cancel` and a newline to standard input. Offline replay drains the bounded worker queue, saves completed work and exits. A bootstrap checkpoints the current catalog and completed writes. A driver call in progress can delay cancellation. Select **Resume** after cancellation or run **Precompile** again to reuse completed entries. Forced rebuild always requests a fresh PSO for each known recipe.
- The worker count follows `LARP_PRELOAD_THREADS` with the normal automatic limits by CPU, RAM and GPU. Avoid overriding the automatic Radeon limit without measurements. Pending writes must complete within `LARP_PRELOAD_FLUSH_S` (default 120 seconds).

For a reproducible check, keep the same executable, profile, environment, GPU, driver and catalog. Compare a cold pass in an isolated cache with an immediate second pass, then verify the blobs and inspect the next game log for manifest hits and actual loads. Compare gameplay separately on the same route. A disk hit alone does not predict a frame-time improvement.
