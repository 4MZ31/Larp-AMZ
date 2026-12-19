//! Use the same isolated runner as benchmark.cmd. No player data or F10 writes.
mod report;
pub use report::Report;

use crate::{profiles::Profiles, runtime, settings};
use anyhow::{Context, Result, ensure};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Check,
    Run,
}

fn command(root: &Path, p: &Profiles, mode: Mode) -> Result<Command> {
    settings::validate(&p.values)?;
    for file in [
        "benchmark.py",
        "bench_session.py",
        "bench_report.py",
        "prologue.csv",
        "prologue-us.csv",
        "benchmark.ini",
    ] {
        runtime::required(root, &format!("bin/{file}"))?;
    }
    // Never implicitly search the current directory or resolve a shell command.
    let path = env::var_os("PATH").unwrap_or_default();
    let python = env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("python.exe"))
        .find(|path| path.is_file())
        .context(
            "Install Python 3.9 or later and add python.exe to PATH, then restart the launcher.",
        )?;
    let mut cmd = runtime::hidden(python, root);
    cmd.args(["-X", "utf8", "-E", "-s", "-B", "-u"])
        .arg(root.join("bin/benchmark.py"))
        .arg("--stream-budget")
        .arg(&p.values["stream_budget"]);
    if p.series_s {
        cmd.arg("--series-s");
    }
    if mode == Mode::Check {
        cmd.arg("--check");
    }
    for (key, var) in [
        ("display_monitor", "LARP_DISPLAY_MONITOR"),
        ("fsr_fg_version", "LARP_FSR_FG_VERSION"),
    ] {
        if p.values[key] != "default" {
            cmd.env(var, &p.values[key]);
        }
    }
    if p.values["mip_precreate"] == "off" {
        cmd.env("LARP_MIPS_PRECREATE", "0");
    }
    cmd.env("LARP_LOG_PSO", "c49c97fcdd54a61a7f328acb102506fe");
    Ok(cmd)
}

// Only accept the UTC directory name emitted after the atomic archive rename.
// A previous, interrupted or concurrent run must never supply a fresh score.
fn archive(root: &Path, name: &str) -> Result<PathBuf> {
    let mask = b"00000000T000000-000000Z";
    ensure!(
        name.len() == mask.len()
            && name.bytes().zip(mask).all(|(byte, &pattern)| {
                if pattern == b'0' {
                    byte.is_ascii_digit()
                } else {
                    byte == pattern
                }
            }),
        "Invalid benchmark report folder"
    );
    Ok(root.join("benchmarks/runs").join(name))
}

fn read_output(out: impl Read, mut update: impl FnMut(String)) -> Result<String> {
    let mut marker = None;
    let mut line = Vec::new();
    // Live progress uses carriage returns, while ordinary messages end in LF.
    for byte in BufReader::new(out).bytes().chain([Ok(b'\n')]) {
        match byte? {
            b'\r' | b'\n' => {
                let text = String::from_utf8_lossy(&line);
                if let Some(name) = text.strip_prefix("LARP_BENCH_ARCHIVE=") {
                    ensure!(marker.is_none(), "Ambiguous benchmark report");
                    marker = Some(name.to_string());
                } else if [
                    "Prologue ",
                    "Replaying ",
                    "Menu ",
                    "Checkpoint ",
                    "Confirming ",
                    "Fullscreen replay",
                ]
                .iter()
                .any(|prefix| text.starts_with(prefix))
                {
                    update(text.into_owned());
                }
                line.clear();
            }
            byte if line.len() < 2048 => line.push(byte),
            _ => {}
        }
    }
    marker.context("The runner did not confirm a report folder. Check the benchmark installation.")
}

pub fn run(
    root: &Path,
    p: &Profiles,
    mode: Mode,
    update: impl FnMut(String),
) -> Result<Option<Report>> {
    let mut cmd = command(root, p, mode)?;
    fs::create_dir_all(root.join("logs"))?;
    let log = root.join("logs/benchmark.log");
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(fs::File::create(&log)?)
        .spawn()
        .context("Cannot start the benchmark. Check your Python 3.9+ installation.")?;
    let marker = read_output(child.stdout.take().unwrap(), update);
    let status = child.wait()?;
    // Code 3 is reserved for a completed, archived run with no valid score.
    // Never recover a report from a crash, setup failure or unrelated run.
    let diagnostic = mode == Mode::Run && status.code() == Some(3);
    if !status.success() && !diagnostic {
        let errors = fs::read_to_string(log).unwrap_or_default();
        let reason = errors
            .lines()
            .rev()
            .find_map(|s| s.strip_prefix("Benchmark stopped - "))
            .filter(|s| s.is_ascii() && !s.contains("[WinError") && !s.contains("[Errno"))
            .unwrap_or("Check Python 3.9+, the game folder and logs/benchmark.log.");
        anyhow::bail!("Benchmark stopped · {reason}");
    }
    let folder = archive(root, &marker?)?;
    if mode == Mode::Check {
        ensure!(
            folder.join("check.log").is_file(),
            "Missing benchmark setup log"
        );
        return Ok(None);
    }
    Ok(Some(Report::load(folder, p.series_s, !diagnostic)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_single_runner_archive_can_select_the_result() {
        let mut lines = vec![];
        let id = read_output(
            &b"Prologue 12%\rPrologue 20%\r\nLARP_BENCH_ARCHIVE=20261218T232000-123456Z\n"[..],
            |line| lines.push(line),
        )
        .unwrap();
        assert_eq!(lines, ["Prologue 12%", "Prologue 20%"]);
        let root = Path::new("root");
        assert_eq!(
            archive(root, &id).unwrap(),
            root.join("benchmarks/runs").join(id)
        );
        for name in [
            "",
            "..",
            "20261218T232000-123456Z-interrupted",
            "20261218T232000/123456Z",
        ] {
            assert!(archive(root, name).is_err());
        }
        for text in ["", "LARP_BENCH_ARCHIVE=a\nLARP_BENCH_ARCHIVE=b\n"] {
            assert!(read_output(text.as_bytes(), |_| {}).is_err());
        }
    }
}
