use super::*;

impl Launcher {
    pub(super) fn benchmark(&mut self, ui: &mut Ui) {
        let series = if self.p.series_s {
            "Series S"
        } else {
            "Series X"
        };
        if let Some(job) = &self.job
            && let Task::Benchmark(mode) = job.task
        {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            let elapsed = job.start.elapsed().as_secs();
            let phase = if mode == Mode::Check {
                "Checking setup"
            } else {
                "Prologue"
            };
            heading(
                ui,
                &format!(
                    "{phase}   /   {series}   ·   {}:{:02}",
                    elapsed / 60,
                    elapsed % 60
                ),
            );
            if mode == Mode::Run {
                info(
                    ui,
                    "Leave the controls untouched until the boat. Then take over for 3 minutes and 5 seconds.",
                );
                info(
                    ui,
                    "Keep the launcher open. Results will appear here after the game closes.",
                );
            } else {
                info(
                    ui,
                    "Checking the game files, profile and recorded route without starting the game.",
                );
            }
            return;
        }

        if let Some(report) = &self.result {
            results(ui, report);
            if button(ui, "Open report folder", false).clicked()
                && let Err(e) = jobs::open_folder(&report.folder)
            {
                self.fail(crate::message(&e));
            }
            ui.add_space(8.);
            rule(ui);
        }
        heading(ui, &format!("Prologue   /   {series}"));
        info(
            ui,
            "60 FPS cap   ·   Separate saves and cache   ·   Python 3.9 or later",
        );
        ui.add_space(4.);
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if self.game.as_os_str().is_empty() {
                    if button(ui, "Choose game folder", true).clicked() {
                        self.start(ui.ctx(), Task::Folder);
                    }
                } else {
                    if button(ui, "Run benchmark", true).clicked() {
                        self.start(ui.ctx(), Task::Benchmark(Mode::Run));
                    }
                    if button(ui, "Check setup", false).clicked() {
                        self.start(ui.ctx(), Task::Benchmark(Mode::Check));
                    }
                }
                if button(ui, "Previous runs", false).clicked()
                    && let Err(e) = jobs::open_folder(&self.root.join("benchmarks/runs"))
                {
                    self.fail(crate::message(&e));
                }
            });
        });
        ui.add_space(12.);
        rule(ui);
        ui.add_space(4.);
        for (step, name, detail) in [
            (
                "01",
                "Automatic replay",
                "Leave the controls untouched. The benchmark follows a recorded route and checks three checkpoints.",
            ),
            (
                "02",
                "Take over at the boat",
                "Collect three packages with your controller. This final 3:05 is excluded from the score.",
            ),
            (
                "03",
                "Review results",
                "The game closes automatically. Return here for frame times, lows, stalls and hardware usage.",
            ),
        ] {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(step).font(title(16.)).color(ROSE));
                ui.add_space(8.);
                ui.vertical(|ui| {
                    ui.label(RichText::new(name).font(title(16.)));
                    info(ui, detail);
                });
            });
            ui.add_space(4.);
        }
        info(
            ui,
            "Change the console on Home. The benchmark uses your monitor, streaming budget, FSR frame generation version and texture precreation preference with its own graphics preset.",
        );
    }
}

fn results(ui: &mut Ui, p: &Report) {
    heading(
        ui,
        &format!("Prologue results   /   {}   ·   Boat excluded", p.console),
    );
    info(
        ui,
        format!(
            "{} frames in {:.2} s   ·   {:.2}% coverage   ·   {} verified inputs",
            p.frames, p.seconds, p.coverage, p.ticks
        ),
    );
    ui.add_space(4.);
    rule(ui);
    ui.columns(4, |cols| {
        for (i, label) in ["Rendered FPS", "1% low", "0.1% low", "0.01% low"]
            .iter()
            .enumerate()
        {
            let col = &mut cols[i];
            info(col, *label);
            let reading = if i == 0 {
                Some((p.fps, p.frames))
            } else {
                p.lows[i - 1]
            };
            if let Some((fps, frames)) = reading {
                col.label(
                    RichText::new(format!("{fps:.2}"))
                        .font(title(28.))
                        .color(if i == 0 { ROSE } else { PAPER }),
                );
                info(
                    col,
                    if i == 0 {
                        "Average".into()
                    } else if frames == 1 {
                        "1 frame".into()
                    } else {
                        format!("{frames} frames")
                    },
                );
            } else {
                info(col, "Unavailable");
            }
        }
    });
    rule(ui);
    ui.label(format!(
        "Frame time     {:.2} ms average     /     {:.2} ms peak",
        p.mean_ms, p.peak_ms
    ));
    ui.label(format!(
        "Stalls     ≥50 ms   {}        ≥100 ms   {}        ≥500 ms   {}",
        p.stalls[0], p.stalls[1], p.stalls[2]
    ));
    rule(ui);
    ui.columns(3, |cols| {
        for (col, label) in cols.iter_mut().zip(["Resource", "Average", "Peak"]) {
            info(col, label);
        }
        for ((label, unit), sample) in [
            ("Game CPU", "%"),
            ("GPU busy", "%"),
            ("Local game VRAM", " MiB"),
            ("Game RAM", " MiB"),
        ]
        .into_iter()
        .zip(p.resources)
        {
            cols[0].label(label);
            for (col, value) in cols[1..]
                .iter_mut()
                .zip([sample.map(|s| s.0), sample.map(|s| s.1)])
            {
                col.label(value.map_or_else(|| "Unavailable".into(), |x| format!("{x:.1}{unit}")));
            }
        }
    });
    if !p.automatic_shutdown {
        ui.colored_label(
            WARN,
            "Automatic shutdown was not confirmed. Only the prologue was scored.",
        );
    }
    ui.add_space(4.);
}
