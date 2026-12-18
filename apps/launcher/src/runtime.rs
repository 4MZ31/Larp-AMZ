//! Native Windows process boundary. Both preparation and play get the same
//! executable, working directory, F10 files, budgets and graphics environment.
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::settings::{self, TITLE_ID, Values};

#[cfg(test)]
mod tests;

const TITLE: &str = "game_scarlett_master.exe";

fn required(root: &Path, file: &str) -> Result<()> {
    let path = root.join(file);
    ensure!(
        path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0),
        "Fichier absent, vide ou inaccessible ({file})"
    );
    Ok(())
}

pub fn check(root: &Path, game: &Path) -> Result<()> {
    ensure!(
        root.is_absolute() && game.is_absolute(),
        "Sélectionnez le dossier du jeu"
    );
    required(root, "bin/larp.exe")?;
    let shaders = root.join("bin/shader-replace");
    let mut entries = fs::read_dir(shaders).context("Dossier bin/shader-replace inaccessible")?;
    ensure!(
        entries.any(|entry| entry.is_ok_and(|e| {
            e.path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("dxil"))
                && e.path().is_file()
        })),
        "Aucun shader DXIL dans bin/shader-replace"
    );
    for file in [
        TITLE,
        "MicrosoftGame.config",
        "common.rpf",
        "appdata0.rpf",
        "levels.rpf",
        "data/ttdb/graphics/ttdb_graphics.ttpf",
    ] {
        required(game, file)?;
    }
    // This Windows distribution ships settings for a single title. Reject
    // unrelated installations instead of preparing the wrong data directory.
    let manifest = fs::read_to_string(game.join("MicrosoftGame.config"))?;
    let id = manifest
        .split_once("<TitleId>")
        .and_then(|(_, text)| text.split_once("</TitleId>"));
    ensure!(
        id.is_some_and(|(v, _)| v.trim().eq_ignore_ascii_case(TITLE_ID)),
        "Identifiant de titre absent ou incompatible dans MicrosoftGame.config"
    );
    Ok(())
}

fn hidden(exe: PathBuf, root: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.current_dir(root)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null());
    // Never mutate the launcher's global environment (other threads are active).
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("LARP_"))
        {
            cmd.env_remove(key);
        }
    }
    cmd
}

fn log_folder(root: &Path, values: &Values) -> PathBuf {
    if values["dred"] == "on" {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        root.join("diagnostics").join(format!("launcher-{time}"))
    } else if values["mip_precreate"] == "off" {
        root.join("logs-no-precreate")
    } else {
        root.join("logs")
    }
}

fn command(
    root: &Path,
    game: &Path,
    series_s: bool,
    values: &Values,
    action: &str,
) -> Result<Command> {
    settings::validate(values)?;
    check(root, game)?;
    for dir in ["data", "cache", "logs"] {
        fs::create_dir_all(root.join(dir)).with_context(|| format!("Création du dossier {dir}"))?;
    }
    let bin = root.join("bin");
    let mut cmd = hidden(bin.join("larp.exe"), root);
    cmd.env("LARP_CACHE_DIR", root.join("cache"))
        .env("LARP_DATA_DIR", root.join("data"))
        .env("LARP_DLSS_PATH", bin.join("dlss"))
        .env("LARP_FSR_PATH", bin.join("fsr"))
        .env("LARP_TRAINER", "1")
        .envs(settings::environment(values));
    if values["gpu_timings"] == "on" {
        cmd.env("LARP_GPU_STAGE_TIMES", "1")
            .env("LARP_GPU_PASS_TIMES", "1")
            .env("LARP_GPU_LIGHTING_TIMES", "1")
            .env(
                "LARP_GPU_REPORT_PATH",
                root.join("logs/prepare-gpu-timings.log"),
            )
            .env("LARP_LOG_PSO", "c49c97fcdd54a61a7f328acb102506fe");
    }
    for (key, var) in [
        ("display_monitor", "LARP_DISPLAY_MONITOR"),
        ("fsr_fg_version", "LARP_FSR_FG_VERSION"),
    ] {
        if values[key] != "default" {
            cmd.env(var, &values[key]);
        }
    }
    if values["dred"] == "on" {
        cmd.env("LARP_LOG", "info");
    }
    // A separate argv entry for the title also handles spaces and Unicode.
    cmd.arg(action).arg(game.join(TITLE));
    if action == "run" {
        cmd.arg("--execute");
    }
    cmd.args(["--console", if series_s { "series-s" } else { "series-x" }]);
    // Let run::menu_choices take F10's standard choices from menu_style.ini.
    // Only custom budgets need the CLI (which locks that row in F10).
    for (key, flag, menu) in [
        (
            "stream_budget",
            "--stream-budget",
            "default 2000 3000 4000 5000 6000",
        ),
        (
            "card_budget",
            "--card-budget",
            "default 4096 6144 8192 10240 12288",
        ),
    ] {
        if !menu.split_ascii_whitespace().any(|v| v == values[key]) {
            cmd.arg(flag).arg(&values[key]);
        }
    }
    Ok(cmd)
}

pub fn precompile(root: &Path, game: &Path, series_s: bool, values: &Values) -> Result<Command> {
    command(root, game, series_s, values, "precompile")
}

pub fn run(
    root: &Path,
    game: &Path,
    series_s: bool,
    values: &Values,
    bootstrap: bool,
) -> Result<Command> {
    let mut cmd = command(root, game, series_s, values, "run")?;
    if bootstrap {
        cmd.env("LARP_PRELOAD", "1").arg("--prep-progress");
    }
    cmd.arg("--");
    if values["intro"] == "off" {
        cmd.arg("-skipToIIS");
    }
    Ok(cmd)
}

pub fn play(root: &Path, game: &Path, series_s: bool, values: &Values) -> Result<Child> {
    let mut cmd = run(root, game, series_s, values, false)?;
    let logs = log_folder(root, values);
    fs::create_dir_all(&logs)?;
    let output = File::create(logs.join("play.log")).context("Impossible d’ouvrir play.log")?;
    if values["gpu_timings"] == "on" {
        cmd.env("LARP_GPU_REPORT_PATH", logs.join("gpu-timings.log"));
    }
    // Duplicate the handle rather than pipe either stream to the launcher.
    // Closing the parent cannot block the game or discard its remaining logs.
    cmd.stdout(output.try_clone()?)
        .stderr(output)
        .spawn()
        .context("Démarrage de bin/larp.exe")
}

/// Explicit opt-in only. Use the packaged, pinned installer, never a command
/// provided in an imported profile or a shell found on the current PATH.
pub fn install_d4r(root: &Path) -> Result<Command> {
    ensure!(root.is_absolute(), "Dossier d’installation invalide");
    required(root, "bin/prepare-d4r.ps1")?;
    let mut buffer = [0u16; 512];
    // SAFETY: the OS writes at most buffer.len() UTF-16 units into the slice.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    ensure!(
        len > 0 && len < buffer.len(),
        "Dossier système Windows inaccessible"
    );
    let system = PathBuf::from(OsString::from_wide(&buffer[..len]));
    let ps = system.join("WindowsPowerShell/v1.0/powershell.exe");
    let mut cmd = hidden(ps, root);
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(root.join("bin/prepare-d4r.ps1"));
    Ok(cmd)
}
