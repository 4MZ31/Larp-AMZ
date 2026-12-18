#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("LARP AMZ requires Windows x64.");
}

#[cfg(windows)]
mod art;
#[cfg(windows)]
mod benchmark;
#[cfg(windows)]
mod hardware;
#[cfg(windows)]
mod jobs;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod profiles;
#[cfg(windows)]
mod runtime;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    if let Err(e) = launch() {
        native::error(&message(&e));
    }
}

/// Windows formats system error descriptions in the OS display language.
/// Preserve application context and the numeric diagnostic code.
#[cfg(windows)]
fn message(e: &anyhow::Error) -> String {
    e.chain()
        .map(|cause| {
            if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                return match io.raw_os_error() {
                    Some(code) => format!("{} (Windows error {code})", io.kind()),
                    None => io.kind().to_string(),
                };
            }
            if let Some(win) = cause.downcast_ref::<windows::core::Error>() {
                return format!("Windows error 0x{:08X}", win.code().0);
            }
            cause.to_string()
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(windows)]
fn launch() -> anyhow::Result<()> {
    use eframe::egui;
    let exe = std::env::current_exe()?;
    let root = exe.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(root.join("launcher"))?;
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("launcher/session.lock"))?;
    anyhow::ensure!(
        lock.try_lock().is_ok(),
        "LARP AMZ is already open for this installation"
    );
    let profiles = profiles::Profiles::open(&root)?;
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1160., 740.])
            .with_min_inner_size([800., 520.])
            .with_icon(art::icon()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "LARP AMZ",
        opts,
        Box::new(move |cc| Ok(Box::new(ui::Launcher::new(&cc.egui_ctx, root, profiles)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
