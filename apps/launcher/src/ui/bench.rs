use super::*;

fn prison_notice(ui: &mut Ui) -> Response {
    Frame::new()
        .fill(WARN.gamma_multiply(0.06))
        .stroke(Stroke::new(1_f32, WARN.gamma_multiply(0.5)))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.;
            ui.label(
                RichText::new("Stuck in prison?")
                    .font(title(16.))
                    .color(WARN),
            );
            ui.label(
                "If the character gets stuck against a wall or another obstacle, close the game and restart the benchmark.",
            );
            info(
                ui,
                "Recorded inputs can fall out of sync depending on your PC hardware and actual frame rate (FPS).",
            );
        })
        .response
}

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
                    "The boat section plays automatically. Leave the controls untouched until the game closes.",
                );
                info(
                    ui,
                    "Keep the launcher open. Results will appear here after the game closes.",
                );
                ui.add_space(4.);
                prison_notice(ui);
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
            "Borderless fullscreen   ·   60 FPS cap   ·   Separate saves   ·   Python 3.9+",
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
        prison_notice(ui);
        ui.add_space(4.);
        for (step, name, detail) in [
            (
                "01",
                "Automatic replay",
                "Leave the controls untouched. Three checkpoints keep the replay in sync.",
            ),
            (
                "02",
                "Boat included",
                "The score includes the recorded boat route. The game closes at the end of the recording.",
            ),
            (
                "03",
                "Review results",
                "Return here for frame times, lows, stalls, hardware usage and cache reuse.",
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
            "Use Precompile in Shaders and pipelines to prepare known pipelines before a run. The benchmark reuses compatible entries automatically. Change the console on Home.",
        );
    }
}

fn results(ui: &mut Ui, report: &Report) {
    heading(
        ui,
        &format!(
            "Prologue results   /   {}   ·   Boat included",
            report.console
        ),
    );
    if let Some(reason) = &report.reason {
        ui.colored_label(WARN, "Not comparable   ·   No score");
        ui.label(reason);
        if report.metrics.is_some() {
            info(
                ui,
                "Diagnostic measurements only. Do not compare these numbers with other runs.",
            );
        }
    }
    let Some(p) = &report.metrics else {
        info(
            ui,
            "No reliable frame measurements available. See result.json for details.",
        );
        cache_results(ui, report);
        return;
    };
    info(
        ui,
        format!(
            "{} frames in {:.2} s   ·   {:.2}% coverage   ·   {} verified inputs",
            p.frames, p.seconds, p.coverage, report.ticks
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
            let diagnostic = report.reason.is_some();
            info(
                col,
                if diagnostic && i == 0 {
                    "Observed FPS"
                } else {
                    *label
                },
            );
            let reading = if i == 0 {
                Some((p.fps, p.frames))
            } else {
                p.lows[i - 1]
            };
            if let Some((fps, frames)) = reading {
                col.label(
                    RichText::new(format!("{fps:.2}"))
                        .font(title(28.))
                        .color(if i == 0 && !diagnostic { ROSE } else { PAPER }),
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
    cache_results(ui, report);
    ui.add_space(4.);
}

fn cache_results(ui: &mut Ui, report: &Report) {
    if let Some(cache) = &report.cache {
        rule(ui);
        ui.columns(3, |cols| {
            for (col, label) in cols.iter_mut().zip(["Cache reuse", "Startup", "Replay"]) {
                info(col, label);
            }
            for (label, values) in ["Shader translations", "Pipeline creations"]
                .iter()
                .zip(cache)
            {
                cols[0].label(*label);
                cols[1].label(&values[0]);
                cols[2].label(&values[1]);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prison_notice_wraps_inside_the_benchmark_column() {
        let ctx = Context::default();
        setup(&ctx);
        let mut heights = Vec::new();
        for width in [820., 360.] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    let notice = prison_notice(ui);
                    assert!(
                        (notice.rect.width() - width).abs() <= 1.,
                        "{width}: {:?}",
                        notice.rect
                    );
                    heights.push(notice.rect.height());
                });
            });
        }
        assert!(heights.last().unwrap() > heights.first().unwrap());
    }
}
