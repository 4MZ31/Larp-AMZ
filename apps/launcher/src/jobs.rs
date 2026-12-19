use crate::{
    benchmark,
    hardware::Hardware,
    native,
    profiles::{self, Profiles},
    runtime,
    settings::{self, Values},
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    Detect,
    Folder,
    Import,
    Check,
    Apply,
    Play,
    PreparePlay,
    Prepare,
    Verify,
    Rebuild,
    Discover(bool),
    Install,
    Benchmark(benchmark::Mode),
}
impl Task {
    pub fn preparation(self) -> bool {
        matches!(
            self,
            Self::Prepare | Self::PreparePlay | Self::Verify | Self::Rebuild | Self::Discover(_)
        )
    }
}

#[derive(Default, Debug, Clone)]
pub struct Progress {
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub translated: u64,
    pub hits: u64,
    pub made: u64,
    pub reused: u64,
    pub missing: u64,
    pub amd_excluded: u64,
}
impl Progress {
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_ascii_whitespace();
        let version = words.next()?;
        let phase = words.next()?;
        if !matches!(
            phase,
            "scan" | "build" | "flush" | "done" | "empty" | "cancelled"
        ) {
            return None;
        }
        let mut counters = words
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        match version {
            "LARP_PREP_V1" if counters.len() == 7 => counters.push(0),
            "LARP_PREP_V2" if counters.len() == 8 => {}
            _ => return None,
        }
        let [
            done,
            total,
            translated,
            hits,
            made,
            reused,
            missing,
            amd_excluded,
        ] = counters.try_into().ok()?;
        Some(Self {
            phase: phase.into(),
            done,
            total,
            translated,
            hits,
            made,
            reused,
            missing,
            amd_excluded,
        })
    }
    fn ready(&self) -> bool {
        self.phase == "done" && self.total > 0 && self.done == self.total && self.missing == 0
    }
    pub fn label(&self) -> &str {
        match self.phase.as_str() {
            "scan" => "Reading the catalog",
            "build" => "Preparing pipelines",
            "flush" => "Writing cache files",
            "done" if self.missing != 0 => "Preparation incomplete",
            "done" => "Catalog processed",
            "empty" => "Empty catalog",
            "cancelled" => "Preparation canceled",
            "bootstrap" => "Discovering pipelines at game startup",
            _ => "Checking files",
        }
    }
}

pub enum Event {
    Hardware(Hardware),
    Folder(PathBuf),
    Import(Values),
    Applied(Box<Profiles>),
    Update(Progress),
    BenchStatus(String),
    BenchResult(Box<benchmark::Report>),
    Started,
    Exited(Values),
    End(Result<String>),
}
#[derive(Default, Clone)]
pub struct Stop {
    requested: Arc<AtomicBool>,
    pipe: Arc<Mutex<Option<ChildStdin>>>,
}
impl Stop {
    pub fn cancel(&self) {
        self.requested.store(true, Ordering::Release);
        if let Some(mut stdin) = self.pipe.lock().unwrap().take() {
            let _ = stdin.write_all(b"cancel\n");
        }
    }
    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }
}
pub struct Job {
    pub task: Task,
    pub rx: mpsc::Receiver<Event>,
    pub stop: Stop,
    pub start: Instant,
    pub playing: bool,
}

struct Worker {
    root: PathBuf,
    game: PathBuf,
    p: Profiles,
    stop: Stop,
    tx: mpsc::Sender<Event>,
    ctx: egui::Context,
}
impl Job {
    pub fn spawn(ctx: &egui::Context, root: &Path, game: &Path, p: &Profiles, task: Task) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Stop::default();
        let mut w = Worker {
            root: root.into(),
            game: game.into(),
            p: p.clone(),
            stop: stop.clone(),
            tx,
            ctx: ctx.clone(),
        };
        std::thread::spawn(move || {
            let result = w.work(task);
            w.send(Event::End(result));
        });
        Self {
            task,
            rx,
            stop,
            start: Instant::now(),
            playing: false,
        }
    }
}
impl Worker {
    fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }
    fn prepare(&self, task: Task, bootstrap: bool) -> Result<Progress> {
        let (root, game, p) = (&self.root, &self.game, &self.p);
        let mut cmd = if bootstrap {
            self.send(Event::Update(Progress {
                phase: "bootstrap".into(),
                ..Default::default()
            }));
            runtime::run(root, game, p.series_s, &p.values, true)?
        } else {
            let mut cmd = runtime::precompile(root, game, p.series_s, &p.values)?;
            if task == Task::Verify {
                cmd.arg("--verify");
            }
            if task == Task::Rebuild {
                cmd.arg("--rebuild");
            }
            cmd
        };
        let log = if bootstrap {
            "logs/discovery.log"
        } else {
            "logs/precompile.log"
        };
        let mut file = fs::File::create(root.join(log))?;
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(file.try_clone()?)
            .stdin(Stdio::piped())
            .spawn()?;
        *self.stop.pipe.lock().unwrap() = child.stdin.take();
        if self.stop.requested() {
            self.stop.cancel();
        }
        let mut last = Progress::default();
        let out = BufReader::new(child.stdout.take().unwrap());
        for line in out.split(b'\n') {
            let Ok(bytes) = line else {
                self.stop.cancel();
                break;
            };
            let _ = file.write_all(&bytes);
            let _ = file.write_all(b"\n");
            if let Some(progress) = Progress::parse(&String::from_utf8_lossy(&bytes)) {
                last = progress;
                self.send(Event::Update(last.clone()));
            }
        }
        let status = child.wait()?;
        self.stop.pipe.lock().unwrap().take();
        ensure!(status.success(), "Engine failed ({status}). See {log}");
        ensure!(
            matches!(last.phase.as_str(), "cancelled" | "done" | "empty"),
            "Could not confirm completion. See {log}"
        );
        Ok(last)
    }

    fn work(&mut self, task: Task) -> Result<String> {
        let root = &self.root;
        match task {
            Task::Detect => {
                self.send(Event::Hardware(Hardware::detect(root)));
                return Ok(String::new());
            }
            Task::Folder => {
                if let Some(path) = native::choose(true)? {
                    runtime::check(root, &path)?;
                    profiles::atomic(
                        &root.join("game-dir.txt"),
                        // Windows PowerShell 5 detects UTF-8 by its BOM in the fallback scripts.
                        &format!(
                            "\u{feff}{}\r\n",
                            path.to_str().context("Unsupported folder path")?
                        ),
                    )?;
                    self.send(Event::Folder(path));
                    return Ok("Game folder verified".into());
                }
                return Ok(String::new());
            }
            Task::Import => {
                if let Some(path) = native::choose(false)? {
                    ensure!(
                        path.metadata()?.len() <= 128 * 1024,
                        "Profile exceeds 128 KiB"
                    );
                    self.send(Event::Import(profiles::decode(&fs::read_to_string(path)?)?));
                    return Ok("Profile imported".into());
                }
                return Ok(String::new());
            }
            Task::Check => {
                runtime::check(root, &self.game)?;
                self.send(Event::Hardware(Hardware::detect(root)));
                return Ok("Required files found · Hardware refreshed".into());
            }
            _ => {}
        }
        ensure!(
            !native::running(root)?,
            "The engine is already running in this installation"
        );
        if task == Task::Install {
            fs::create_dir_all(root.join("logs"))?;
            let log = fs::File::create(root.join("logs/d4r-install.log"))?;
            let status = runtime::install_d4r(root)?
                .stdout(log.try_clone()?)
                .stderr(log)
                .status()?;
            self.send(Event::Hardware(Hardware::detect(root)));
            ensure!(
                status.success(),
                "d4r setup failed. See logs/d4r-install.log"
            );
            return Ok("d4r setup complete".into());
        }
        runtime::check(root, &self.game)?;
        // A benchmark must never apply a profile to the player's F10 files.
        if let Task::Benchmark(mode) = task {
            let result = benchmark::run(root, &self.p, mode, |line| {
                self.send(Event::BenchStatus(line));
            })?;
            if let Some(report) = result {
                let message = if report.reason.is_some() {
                    "Benchmark complete · Not comparable · See run details"
                } else {
                    "Benchmark complete · Prologue results ready"
                };
                self.send(Event::BenchResult(Box::new(report)));
                return Ok(message.into());
            }
            return Ok("Setup verified · The game was not started".into());
        }
        self.p.merge(settings::load(root)?);
        self.p.apply(root)?;
        self.send(Event::Applied(Box::new(self.p.clone())));
        if task == Task::Apply {
            return Ok("F10 settings updated".into());
        }
        if task.preparation() {
            let last = self.prepare(task, matches!(task, Task::Discover(_)))?;
            if self.stop.requested() || last.phase == "cancelled" {
                return Ok("Preparation stopped · You can resume later".into());
            }
            if !matches!(task, Task::PreparePlay | Task::Discover(true)) || !last.ready() {
                return Ok(if last.missing > 0 {
                    format!("Unverified items: {} · Check the logs", last.missing)
                } else if task == Task::Verify && last.phase == "done" {
                    "Verification complete".into()
                } else {
                    last.label().into()
                });
            }
        }
        if self.stop.requested() {
            return Ok("Launch canceled".into());
        }
        let mut child = runtime::play(root, &self.game, self.p.series_s, &self.p.values)?;
        self.send(Event::Started);
        let status = child.wait()?;
        while native::running(root)? {
            std::thread::sleep(Duration::from_secs(1));
        }
        ensure!(
            status.success(),
            "Game exited with an error ({status}). See play.log"
        );
        self.send(Event::Exited(settings::load(root)?));
        Ok("Session ended".into())
    }
}

pub fn open_folder(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    let windows = std::env::var_os("SystemRoot").context("Windows folder not found")?;
    Command::new(PathBuf::from(windows).join("explorer.exe"))
        .arg(path)
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_catalogue_can_auto_start() {
        let ready = Progress::parse("LARP_PREP_V2 done 83908 83908 0 0 0 83902 0 6").unwrap();
        assert!(ready.ready());
        assert_eq!(ready.amd_excluded, 6);
        for line in [
            "LARP_PREP_V2 done 83908 83908 0 0 0 83901 1 6",
            "LARP_PREP_V2 cancelled 83908 83908 0 0 0 83902 0 6",
            "LARP_PREP_V2 done 0 0 0 0 0 0 0 0",
            "LARP_PREP_V2 done 2 4 0 0 0 2 0 0",
        ] {
            assert!(!Progress::parse(line).unwrap().ready());
        }
        assert!(Progress::parse("LARP_PREP_V2 done 1 1 0 0 0 1 0").is_none());
    }
    #[test]
    fn progress_accepts_only_complete_engine_messages() {
        for bad in [
            "log LARP_PREP_V1 done 1 1 1 1 1 1 1",
            "LARP_PREP_V1 done 1 2",
            "LARP_PREP_V1 fake 0 0 0 0 0 0 0",
            "LARP_PREP_V1 done 1 0 1 0 0 0 -1",
        ] {
            assert!(Progress::parse(bad).is_none());
        }
        let p = Progress::parse("LARP_PREP_V1 build 19 41 2 3 5 13 1\r").unwrap();
        assert_eq!(
            (
                p.done,
                p.total,
                p.translated,
                p.hits,
                p.made,
                p.reused,
                p.missing
            ),
            (19, 41, 2, 3, 5, 13, 1)
        );
    }
}
