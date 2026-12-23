//! Settings outside larp_game's table. Keep the menu values in the same
//! vocabulary as run::menu_choices. Only this allowlist can set child variables.
use super::Field;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Store {
    Menu,
    Options,
    Layer,
    Launcher,
    Env(&'static str),
}
use Store::*;

// Key, launcher page, destination, label, choices (default first), hint.
type Extra = (
    &'static str,
    usize,
    Store,
    &'static str,
    &'static str,
    &'static str,
);

#[rustfmt::skip]
pub(super) const EXTRA: &[Extra] = &[
    ("display_monitor", 1, Options, "Monitor", "default 1 2 3 4", "Use the Windows display number or let Windows choose"),
    ("display_mode", 1, Menu, "Display mode", "windowed borderless", "Fullscreen uses a borderless window"),
    ("stretch", 1, Menu, "Stretch image", "0 1", "Fill the window without preserving the aspect ratio"),
    ("no_tearing", 1, Env("LARP_NO_TEARING"), "Prevent tearing", "off on", "Disable the DXGI tearing flag. This may affect variable refresh rate"),
    ("hdr", 1, Env("LARP_HDR"), "HDR10", "off on", "Enable HDR in Windows first"),
    ("hdr_max_nits", 1, Env("LARP_HDR_MAX_NITS"), "Peak HDR brightness (nits)", "default 400 600 800 1000 1400 2000 4000", "By default, the engine queries the monitor"),
    ("hdr_paper_white", 1, Env("LARP_HDR_PAPER_WHITE"), "UI paper white (nits)", "default 80 100 150 200 250 300 400 500", "Only available in HDR10"),
    ("upscaler_scale", 3, Env("LARP_UPSCALER_SCALE"), "Manual render scale (%)", "default 33 40 50 58 60 67 70 75 77 80 85 90 95 100", "Override the F10 upscaler mode and lock it for this session"),
    ("dlss_preset", 3, Env("LARP_DLSS_PRESET"), "Requested DLSS preset", "default A B C D E F G H I J K L M N O", "Defaults to M. The NGX provider and installed models determine the actual preset, including with d4r"),
    ("fsr_version", 3, Env("LARP_FSR_VERSION"), "Preferred FSR version", "default 2.3 3.1 4.0 4.1", "Super resolution only. If the driver lacks this version, the provider chooses one"),
    ("fsr_auto_exposure", 3, Env("LARP_FSR_AUTO_EXPOSURE"), "FSR auto exposure", "default off", "Experimental. Use the game setting or turn it off"),
    ("fsr_pre_exposure", 3, Env("LARP_FSR_PRE_EXPOSURE"), "FSR pre-exposure", "default 0.25 0.5 1 2 4", "Experimental. Override pre-exposure on each FSR call"),
    ("fsr_fg_version", 4, Options, "Preferred FSR FG version", "default 3.1 4.0", "The driver uses the latest version if the requested version is unavailable"),
    ("fg_backend", 4, Menu, "DLSS FG backend", "ngx streamline", "Streamline requires its DLLs and a dedicated swap chain"),
    ("fg_hudless", 4, Env("LARP_FG_HUDLESS"), "Exclude HUD", "on off", "Use the frame captured before the HUD is drawn"),
    ("fg_pace_made", 4, Env("LARP_FG_PACE_MADE"), "Pace after generation", "on off", "Start pacing with the first generated frame"),
    ("reflex_sleep", 4, Env("LARP_REFLEX_SLEEP"), "Reflex CPU sleep", "on off", "Reflex markers stay active even when sleep is off"),
    ("stream_budget", 5, Menu, "Streaming budget (MB)", "default 2000 3000 3500 4000 5000 6000", "The game caps this at 3,977 MB on Series S and 6,236 MB on Series X"),
    ("card_budget", 5, Menu, "VRAM limit (MB)", "default 4096 6144 8192 10240 12288 16384", "Request a limit from the game's memory manager"),
    ("mip_precreate", 5, Env("LARP_MIPS_PRECREATE"), "Precreate textures", "on off", "Supported on Radeon under native Windows when enough memory is available"),
    ("kept_mips_mb", 5, Env("LARP_KEPT_MIPS_MB"), "Unused textures (MiB)", "default 0 128 256 384 512 768 1024", "Set to zero to discard unused textures"),
    ("dstorage_workers", 5, Env("LARP_DSTORAGE_WORKERS"), "DirectStorage workers", "default 1 2 4 6 8 12 16", "A manual count overrides the RAM limit"),
    ("dstorage_staging_mb", 5, Env("LARP_DSTORAGE_STAGING_MB"), "DirectStorage buffer (MiB)", "default 16 32 64 128 256 512", "Staging memory for decompression"),
    ("cores", 5, Env("LARP_CORES"), "CPU affinity", "default fast ccd title free", "Use fast cores, the first CCD, console placement or unrestricted scheduling"),
    ("even_pacing", 5, Env("LARP_EVEN_PACING"), "Even frame pacing", "off on", "Experimental. Skip catch-up after a late frame"),
    ("preload_threads", 5, Env("LARP_PRELOAD_THREADS"), "Compilation threads", "default 1 2 3 4 6 8", "Automatic selection considers GPU and RAM. A manual count overrides the memory limit"),
    ("pipeline_hold_priority", 5, Env("LARP_PIPELINE_HOLD_PRIORITY"), "Compilation priority", "below normal", "Applies during preparation in the menu"),
    ("pipeline_wait_ms", 5, Env("LARP_PIPELINE_WAIT_MS"), "Pipeline wait (ms)", "default 0 2 4 8 12 16", "Per-frame time budget for temporary pipelines"),
    ("keep_graphics_pipelines", 5, Layer, "Keep all pipelines", "default off on", "Requires at least 64 GB of RAM and enough available commit space"),
    ("keep_drawn_pipelines", 5, Env("LARP_KEEP_DRAWN_PIPELINES"), "Keep used pipelines", "on off", "Retention depends on available RAM"),
    ("keep_world_load", 5, Env("LARP_KEEP_WORLD_LOAD"), "Keep pipelines during world loading", "off on", "Keep up to 256 additional pipelines in RAM"),
    ("quad_prewarm", 5, Env("LARP_QUAD_PREWARM"), "Prewarm fade variants", "off on", "Increases RAM use"),
    ("intro", 8, Launcher, "Intro video", "off on", "When off, the launcher passes -skipToIIS"),
    ("controls", 8, Menu, "Controls", "auto mnk pad", "Detect automatically or choose keyboard and mouse or controller"),
    ("prompts", 8, Menu, "Button prompts", "auto xbox playstation keys", ""),
    ("ds_triggers", 8, Menu, "DualSense triggers", "auto 1 0", ""),
    ("ds_trigger_strength", 8, Menu, "Trigger strength", "strong medium weak off", ""),
    ("ds_lightbar", 8, Menu, "DualSense light bar", "dynamic off blue red amber magenta white", ""),
    ("ds_haptics", 8, Menu, "DualSense USB haptics", "auto 1 0", ""),
    ("haptics_gain", 8, Menu, "Haptic gain (dB)", "8 0 4 6 10 12 14", ""),
    ("advisor", 8, Menu, "Startup tips", "1 0", ""),
    ("host_ram_floor_mb", 8, Env("LARP_HOST_RAM_FLOOR_MB"), "RAM reserve (MiB)", "default 512 768 1024 2048 4096 8192", "Threshold for creating GPU-side copies"),
    ("wait_spin_us", 8, Env("LARP_WAIT_SPIN_US"), "Spin wait (µs)", "default 0 25 50 100 150 200", "May increase CPU usage"),
    ("residency_priority", 8, Env("LARP_RESIDENCY_PRIORITY"), "WDDM memory priorities", "on off", ""),
    ("opt_copy_batch", 8, Env("LARP_OPT_COPY_BATCH"), "Batch GPU copies", "on off", ""),
    ("quad_variant_wait", 8, Env("LARP_QUAD_VARIANT_WAIT"), "Wait for fade variants", "off on", "May cause a pause on first use"),
    ("warm_manifest", 8, Env("LARP_WARM_MANIFEST"), "Pipeline manifest", "on verify off", "Verify retranslates shaders to compare blob names"),
    ("pipeline_blobs_memory_mb", 8, Env("LARP_PIPELINE_BLOBS_MEMORY_MB"), "PSO cache in RAM (MiB)", "default 0 256 512 1024 2048", "Used only when the driver or adapter prevents disk caching"),
    ("perf_overlay", 9, Menu, "F9 panel at startup", "0 mini 1", ""),
    ("panel_corner", 9, Menu, "Panel position", "top-left top-right bottom-left bottom-right", ""),
    ("panel_scale", 9, Menu, "Panel scale (%)", "100 50 60 70 80 90 110 120 130 140 150", ""),
    ("panel_opacity", 9, Menu, "Panel opacity (%)", "50 0 25 75 100", ""),
    ("panel_color", 9, Menu, "Panel background", "black plum graphite navy petrol forest wine violet brown midnight", ""),
    ("panel_small_detail", 9, Menu, "Compact panel details", "1 0", ""),
    ("dred", 9, Env("LARP_D3D12_DRED"), "DRED diagnostics", "off on", "Write a separate diagnostic log if the device is lost"),
    ("gpu_timings", 9, Launcher, "Detailed GPU timings", "on pacing off", "On logs GPU stages, passes and lighting. Pacing keeps frame intervals without GPU queries."),
    ("name_objects", 9, Env("LARP_NAME_OBJECTS"), "Name D3D12 objects", "off on", ""),
    ("stacks_at_kill", 9, Env("LARP_STACKS_AT_KILL"), "Stack traces on watchdog shutdown", "off on", ""),
    ("dlss_log", 9, Env("LARP_DLSS_LOG"), "DLSS log", "off on", ""),
];

pub(super) fn fields() -> impl Iterator<Item = Field> {
    EXTRA
        .iter()
        .map(|&(key, page, _, label, choices, about)| Field {
            key,
            page,
            label: label.to_owned(),
            about: about.to_owned(),
            choices: choices
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect(),
            experimental: matches!(
                key,
                "fsr_auto_exposure" | "fsr_pre_exposure" | "even_pacing"
            ),
        })
}
