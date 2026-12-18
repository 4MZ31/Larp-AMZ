use super::*;

// Mirror larp_gpu::dlss::render_size, including its 16-pixel upper bound.
// The provider can still refuse the request when the game initializes.
fn internal_size(v: &settings::Values) -> Option<(u32, u32)> {
    if matches!(v["upscaler"].as_str(), "default" | "off") {
        return None;
    }
    let (w, h) = v["resolution"].split_once('x')?;
    let scale = if v["upscaler_scale"] != "default" {
        v["upscaler_scale"].parse::<f32>().ok()? / 100.
    } else {
        let mode = larp_game::settings::SETTINGS
            .iter()
            .find(|f| f.key == "upscaler_mode")?;
        mode.choices
            .iter()
            .find(|c| c.text == v["upscaler_mode"])
            .map_or(0.5, |c| c.value as f32)
    };
    let side = |n: u32| {
        ((n as f64 * scale as f64 / 16.).round() as u32)
            .min(n / 16)
            .max(1)
            * 16
    };
    Some((side(w.parse().ok()?), side(h.parse().ok()?)))
}

#[test]
fn render_grid_respects_output_and_manual_override() {
    let mut v = settings::defaults();
    v.insert("resolution".into(), "1920x1080".into());
    assert_eq!(internal_size(&v), Some((1920, 1072)));
    v.insert("upscaler_scale".into(), "50".into());
    assert_eq!(internal_size(&v), Some((960, 544)));
    v.insert("upscaler".into(), "off".into());
    assert_eq!(internal_size(&v), None);
}

fn pair(ui: &mut Ui, label: &str, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.add_sized(
            [144., 24.],
            Label::new(RichText::new(label).color(MUTED)).halign(Align::Min),
        );
        ui.label(RichText::new(text).color(PAPER));
    });
}
fn clock(d: Duration) -> String {
    format!("{} min {:02} s", d.as_secs() / 60, d.as_secs() % 60)
}
fn metric(ui: &mut Ui, label: &str, text: &str, page: usize) -> bool {
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::click());
    if res.hovered() {
        ui.painter().rect_filled(r, 8, RAISED);
    }
    art::glyph(ui.painter(), r.left_center() + vec2(16., 0.), page, MUTED);
    ui.painter().text(
        r.min + vec2(40., 8.),
        Align2::LEFT_TOP,
        label,
        font(14.),
        MUTED,
    );
    let galley = ui
        .painter()
        .layout(text.to_owned(), title(17.), PAPER, f32::INFINITY);
    let scale = ((r.width() - 68.) / galley.size().x).min(1.);
    ui.painter().text(
        r.min + vec2(40., 28.),
        Align2::LEFT_TOP,
        text,
        title((17. * scale).max(12.)),
        PAPER,
    );
    ui.painter().text(
        r.right_center() - vec2(12., 2.),
        Align2::RIGHT_CENTER,
        "›",
        font(24.),
        MUTED,
    );
    focus(ui, &res);
    res.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

impl Launcher {
    fn cache_status(&self) -> String {
        let p = &self.progress;
        if self
            .job
            .as_ref()
            .is_some_and(|j| j.task.preparation() && !j.playing)
        {
            p.label().into()
        } else if p.phase == "done" {
            format!("{} processed · {} unverified", p.done, p.missing)
        } else if p.phase == "cancelled" {
            "Paused · Resume".into()
        } else if self.cache_seen {
            "Check catalog".into()
        } else {
            "First preparation".into()
        }
    }
    pub(super) fn home(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        let height = (width * 0.39)
            .clamp(280., 440.)
            .min((ui.ctx().content_rect().height() * 0.5).max(280.));
        let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        art::coast(ui.painter(), r);
        let x = r.left() + 32.;
        let y = r.center().y - 76.;
        let console = if self.p.series_s {
            "Xbox Series S"
        } else {
            "Xbox Series X"
        };
        ui.painter().text(
            pos2(x, y),
            Align2::LEFT_TOP,
            format!("Profile  /  {}", self.p.name),
            title(16.),
            PAPER,
        );
        ui.painter().text(
            pos2(x - 2., y + 24.),
            Align2::LEFT_TOP,
            console,
            title((width * 0.057).clamp(34., 56.)),
            PAPER,
        );
        let configured = !self.game.as_os_str().is_empty();
        let busy = self.job.is_some();
        let cy = y + 124.;
        let main = if configured {
            "Play"
        } else {
            "Choose game folder"
        };
        let a = Rect::from_min_size(pos2(x, cy), vec2(if configured { 124. } else { 232. }, 48.));
        let res = ui.interact(
            a,
            Id::new("play"),
            if busy { Sense::hover() } else { Sense::click() },
        );
        if self.initial_focus && !busy {
            res.request_focus();
        }
        ui.painter().rect_filled(
            a,
            8,
            if res.hovered() {
                Color32::from_rgb(255, 148, 190)
            } else {
                ROSE
            },
        );
        art::glyph(ui.painter(), a.left_center() + vec2(24., 0.), 11, INK);
        ui.painter().text(
            a.center() + vec2(10., -1.),
            Align2::CENTER_CENTER,
            main,
            title(17.),
            INK,
        );
        if res.has_focus() {
            ui.painter().rect_stroke(
                a.expand(4.),
                12,
                Stroke::new(1.5_f32, PAPER),
                StrokeKind::Inside,
            );
        }
        if res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.start(ui.ctx(), if configured { Task::Play } else { Task::Folder });
        }
        if configured {
            let b = Rect::from_min_size(pos2(a.right() + 12., cy), vec2(168., 48.));
            let res = ui.interact(
                b,
                Id::new("prepare_play"),
                if busy { Sense::hover() } else { Sense::click() },
            );
            ui.painter()
                .rect_filled(b, 8, if res.hovered() { LINE } else { RAISED });
            ui.painter().text(
                b.center(),
                Align2::CENTER_CENTER,
                "Prepare and play",
                title(16.),
                PAPER,
            );
            focus(ui, &res);
            if res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.start(ui.ctx(), Task::PreparePlay);
            }
            let c = Rect::from_min_size(pos2(b.right() + 12., cy), vec2(140., 48.));
            let res = ui.interact(c, Id::new("benchmark"), Sense::click());
            ui.painter()
                .rect_filled(c, 8, if res.hovered() { LINE } else { RAISED });
            art::glyph(
                ui.painter(),
                c.left_center() + vec2(22., 0.),
                BENCHMARK,
                PAPER,
            );
            ui.painter().text(
                c.center() + vec2(12., -1.),
                Align2::CENTER_CENTER,
                "Benchmark",
                title(16.),
                PAPER,
            );
            focus(ui, &res);
            if res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.page(BENCHMARK);
            }
        }
        Frame::new()
            .inner_margin(Margin::symmetric(28, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    heading(ui, "Configuration");
                    ui.add_space(12.);
                    ui.add_enabled_ui(!busy, |ui| {
                        for (s, label) in [(false, "Series X"), (true, "Series S")] {
                            let res = ui.selectable_label(self.p.series_s == s, label);
                            focus(ui, &res);
                            if res.clicked() && s != self.p.series_s {
                                self.p.switch();
                                self.change();
                            }
                        }
                    });
                });
                info(
                    ui,
                    if self.p.series_s {
                        "Series S · 3,977 MB game streaming budget"
                    } else {
                        "Series X · 6,236 MB game streaming budget"
                    },
                );
                ui.add_space(4.);
                rule(ui);
                let v = &self.p.values;
                let scale = if v["upscaler_scale"] == "default" {
                    value(&v["upscaler_mode"])
                } else {
                    format!("{}%", v["upscaler_scale"])
                };
                let upscale = match v["upscaler"].as_str() {
                    "off" => "Game renderer".into(),
                    "default" => "Automatic".into(),
                    "dlss"
                        if self
                            .hw
                            .as_ref()
                            .is_some_and(|h| h.vendor == 0x1002 && h.has("d4r")) =>
                    {
                        format!("DLSS · d4r · {scale}")
                    }
                    other => format!("{} · {scale}", value(other)),
                };
                let fg = match v["frame_generation"].as_str() {
                    "off" | "default" => value(&v["frame_generation"]),
                    x => format!("{} · {}", value(&v["frame_generator"]), value(x)),
                };
                let output = if v["frame_rate"] == "default" {
                    value(&v["resolution"])
                } else {
                    format!("{} · {} FPS", value(&v["resolution"]), v["frame_rate"])
                };
                let gpu = self
                    .hw
                    .as_ref()
                    .map(|h| {
                        if h.gpu.is_empty() {
                            "Check GPU detection"
                        } else {
                            h.gpu.as_str()
                        }
                    })
                    .unwrap_or("Detecting…")
                    .to_owned();
                let cache = self.cache_status();
                let rows = [
                    ("Graphics card", gpu, 9),
                    ("Display", output, 1),
                    ("Upscaling", upscale, 3),
                    ("Frame Generation", fg, 4),
                    ("Shaders and pipelines", cache, 6),
                    ("Active profile", self.p.name.clone(), 7),
                ];
                for row in rows.chunks(2) {
                    ui.columns(2, |cols| {
                        for (col, (label, text, page)) in cols.iter_mut().zip(row) {
                            if metric(col, label, text, *page) {
                                self.page(*page);
                            }
                        }
                    });
                }
                if let Some(message) = self.hw.as_ref().and_then(|h| h.problem.as_ref()) {
                    ui.colored_label(WARN, message);
                }
            });
    }

    pub(super) fn preparation(&mut self, ui: &mut Ui) {
        let active = self
            .job
            .as_ref()
            .filter(|j| j.task.preparation() && !j.playing);
        if let Some(job) = active {
            self.elapsed = job.start.elapsed();
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let p = &self.progress;
        let summary = if active.is_none() && p.phase.is_empty() {
            self.cache_status()
        } else {
            p.label().into()
        };
        heading(ui, &summary);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
        let y = r.center().y;
        ui.painter().line_segment(
            [pos2(r.left(), y), pos2(r.right(), y)],
            Stroke::new(3_f32, LINE),
        );
        if p.total > 0 {
            let end = r.left() + r.width() * (p.done as f32 / p.total as f32).min(1.);
            ui.painter()
                .line_segment([pos2(r.left(), y), pos2(end, y)], Stroke::new(3_f32, ROSE));
            ui.painter().circle_filled(pos2(end, y), 5., ROSE);
            pair(
                ui,
                "Catalog",
                &format!(
                    "{} / {}   ·   {} remaining",
                    p.done,
                    p.total,
                    p.total.saturating_sub(p.done)
                ),
            );
        }
        if !p.phase.is_empty() {
            pair(
                ui,
                "Shaders",
                &format!("{} translated   ·   {} reused", p.translated, p.hits),
            );
            pair(
                ui,
                "Pipelines",
                &format!("{} compiled   ·   {} reused", p.made, p.reused),
            );
            pair(ui, "Unverified", &p.missing.to_string());
            if p.amd_excluded != 0 {
                pair(ui, "AMD exclusions", &p.amd_excluded.to_string());
            }
            pair(ui, "Elapsed time", &clock(self.elapsed));
            if p.done > 0 && p.done < p.total && active.is_some() {
                let secs = self.elapsed.as_secs_f64() * ((p.total - p.done) as f64 / p.done as f64);
                pair(
                    ui,
                    "Time left",
                    &format!("≈ {}", clock(Duration::from_secs_f64(secs.min(864000.)))),
                );
            }
        }
        ui.add_space(12.);
        if let Some(job) = active {
            if button(
                ui,
                if job.stop.requested() {
                    "Stopping…"
                } else {
                    "Cancel"
                },
                false,
            )
            .clicked()
            {
                job.stop.cancel();
            }
        } else {
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (t, label) in [
                        (Task::PreparePlay, "Prepare and play"),
                        (
                            Task::Prepare,
                            if self.progress.phase == "cancelled" {
                                "Resume"
                            } else {
                                "Precompile"
                            },
                        ),
                        (Task::Verify, "Verify"),
                        (Task::Rebuild, "Rebuild"),
                    ] {
                        if button(ui, label, t == Task::PreparePlay).clicked() {
                            if t == Task::Rebuild {
                                self.confirm = Some(t);
                            } else {
                                self.start(ui.ctx(), t);
                            }
                        }
                    }
                });
            });
        }
        ui.add_space(16.);
        rule(ui);
        info(
            ui,
            "With an empty catalog, discovery asks to run the game up to the menu. Verify never starts the game.",
        );
        info(
            ui,
            "The catalog grows as you play. New effects may still need to compile during a session.",
        );
        if self.progress.missing > 0 {
            info(
                ui,
                "Select Play on the Home screen to process any remaining items as needed.",
            );
        }
    }

    pub(super) fn profiles(&mut self, ui: &mut Ui) {
        let index = self.hw.as_ref().map(|h| profiles::recommended(h.vram));
        let series = if self.p.series_s {
            "Series S"
        } else {
            "Series X"
        };
        info(
            ui,
            format!(
                "{series}   /   {}   ·   Each console keeps its own settings",
                self.p.name
            ),
        );
        ui.add_enabled_ui(self.job.is_none(),|ui|{
            ui.horizontal_wrapped(|ui|{
                for (i,label) in profiles::PRESETS.iter().enumerate(){
                    if button(ui,label,self.p.name==*label).clicked(){
                        profiles::preset(i,&mut self.p.values);self.p.name=label.to_string();self.change();
                    }
                }
            });
            if let Some(i)=index{
                info(ui,format!("Recommended for your VRAM · {}. Presets adjust FSR, textures, motion blur and frame generation while keeping the output resolution.",profiles::PRESETS[i]));
            }
            ui.add_space(8.);
            rule(ui);
            heading(ui,"My profiles");
            ui.horizontal_wrapped(|ui|{
                ui.add(TextEdit::singleline(&mut self.name).hint_text("Profile name").char_limit(40).desired_width(220.));
                let name=self.name.trim().to_owned();
                if button(ui,if self.p.saved.contains_key(&name){"Update"}else{"Save"},false).clicked(){
                    if profiles::valid_name(&name){
                        self.p.saved.insert(name.clone(),self.p.values.clone());self.p.name=name;self.change();
                    }else{self.fail("Use a unique name of 1 to 40 characters without square brackets or equal signs.".into());}
                }
            });
            for name in self.p.saved.keys().cloned().collect::<Vec<_>>(){
                ui.horizontal_wrapped(|ui|{
                    if button(ui,&name,false).clicked(){
                        self.p.values=self.p.saved[&name].clone();self.name=name.clone();self.p.name=name.clone();self.change();
                    }
                    if ui.button("Delete").clicked(){
                        self.p.saved.remove(&name);
                        if self.p.name==name{self.p.name=CUSTOM.into();}
                        self.change();
                    }
                });
            }
            ui.horizontal_wrapped(|ui|{
                if button(ui,"Import",false).clicked(){self.start(ui.ctx(),Task::Import);}
                if button(ui,"Export",false).clicked(){
                    let folder=self.root.join("launcher");
                    let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
                    let file=format!("profile-{stamp}.ini");
                    match profiles::atomic(&folder.join(&file),&profiles::encode(&self.p.values)){
                        Ok(())=>{self.error=false;self.status=format!("Profile saved to launcher/{file}");}
                        Err(e)=>self.fail(crate::message(&e)),
                    }
                }
                if button(ui,"Open profiles folder",false).clicked(){self.folder("launcher");}
            });
            rule(ui);
            ui.horizontal_wrapped(|ui|{
                if button(ui,"Apply to F10",true).clicked(){self.start(ui.ctx(),Task::Apply);}
                if button(ui,"Reset",false).clicked(){self.p.values=settings::defaults();self.p.name=CUSTOM.into();self.change();}
                if ui.add_enabled(self.p.good.is_some(),Button::new("Last successful session")).clicked(){
                    let (series_s,v)=self.p.good.clone().unwrap();
                    if series_s!=self.p.series_s{self.p.switch();}
                    self.p.values=v;self.p.name=CUSTOM.into();self.change();
                }
            });
            if ui.checkbox(&mut self.p.close,"Close the launcher when the game starts").changed(){self.change();}
            info(ui,"Keep the launcher open to save your settings when the game exits normally.");
        });
    }

    fn folder(&mut self, name: &str) {
        if let Err(e) = jobs::open_folder(&self.root.join(name)) {
            self.fail(crate::message(&e));
        }
    }
    pub(super) fn diagnostics(&mut self, ui: &mut Ui) {
        info(
            ui,
            if self.game.as_os_str().is_empty() {
                "Choose a game folder first".into()
            } else {
                self.game.display().to_string()
            },
        );
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, t) in [
                    ("Game folder", Task::Folder),
                    ("Check files", Task::Check),
                    ("Prepare d4r", Task::Install),
                ] {
                    if button(ui, label, false).clicked() {
                        if t == Task::Install {
                            self.confirm = Some(t);
                        } else {
                            self.start(ui.ctx(), t);
                        }
                    }
                }
            });
        });
        if let Some(h) = &self.hw {
            let mut rows = vec![
                ("System", h.os.clone()),
                ("Processor", h.cpu.clone()),
                ("RAM", format!("{} MiB", h.ram)),
                ("Graphics card", h.gpu.clone()),
                ("Driver", h.driver.clone()),
                ("Dedicated VRAM", format!("{} MiB", h.vram)),
                (
                    "Free DXGI budget",
                    h.budget
                        .map(|b| format!("{b} MiB for this process"))
                        .unwrap_or_else(|| "—".into()),
                ),
                (
                    "DirectX 12",
                    h.problem.clone().unwrap_or_else(|| {
                        format!(
                            "FL 12.0 · enhanced barriers · DXR {}",
                            h.dxr
                                .map(|v| format!("{}.{}", v / 10, v % 10))
                                .unwrap_or_else(|| "unknown".into())
                        )
                    }),
                ),
            ];
            for s in &h.screens {
                rows.push((
                    "Display",
                    format!("{} · {} · {} modes", s.id, s.current, s.modes.len()),
                ));
            }
            for (name, version) in &h.installed {
                rows.push((*name, version.clone().unwrap_or_else(|| "Missing".into())));
            }
            self.report = format!(
                "LARP AMZ {}\nConsole Series {}\n",
                self.build,
                if self.p.series_s { "S" } else { "X" }
            );
            for (k, v) in &rows {
                self.report.push_str(&format!("{k} = {v}\n"));
            }
            self.report.push_str(&profiles::encode(&self.p.values));
            rule(ui);
            for (k, v) in rows.iter().take(8) {
                pair(ui, k, v);
            }
            ui.collapsing("Monitors and installed components", |ui| {
                for (k, v) in rows.iter().skip(8) {
                    pair(ui, k, v);
                }
                for s in &h.screens {
                    let modes = s
                        .modes
                        .iter()
                        .map(|(w, h, hz)| format!("{w}×{h} {hz} Hz"))
                        .collect::<Vec<_>>()
                        .join("   ·   ");
                    info(ui, format!("Display {}   /   {modes}", s.id));
                }
                info(
                    ui,
                    "The driver may still be unable to initialize an installed component.",
                );
            });
        }
        ui.horizontal_wrapped(|ui| {
            if button(ui, "Open logs", false).clicked() {
                self.folder(if self.p.values["dred"] == "on" {
                    "diagnostics"
                } else if self.p.values["mip_precreate"] == "off" {
                    "logs-no-precreate"
                } else {
                    "logs"
                });
            }
            if button(ui, "Export diagnostics", false).clicked() {
                match profiles::atomic(&self.root.join("launcher/diagnostic.txt"), &self.report) {
                    Ok(()) => {
                        self.error = false;
                        self.status = "Local report · launcher/diagnostic.txt".into();
                    }
                    Err(e) => self.fail(crate::message(&e)),
                }
            }
        });
        rule(ui);
    }
    pub(super) fn options(&mut self, ui: &mut Ui) {
        if self.page == 1
            && let Some(h) = &self.hw
        {
            for s in &h.screens {
                info(
                    ui,
                    format!(
                        "Display {} · {} · Windows manages the refresh rate",
                        s.id, s.current
                    ),
                );
            }
        }
        if self.page == 4 {
            info(
                ui,
                "FSR, Ditto and XeSS FG support up to 2×. Availability depends on the driver.",
            );
        }
        if self.page == 3 {
            if let Some((w, h)) = internal_size(&self.p.values) {
                info(
                    ui,
                    format!(
                        "Requested render size · {w} × {h}   /   Output · {}",
                        value(&self.p.values["resolution"])
                    ),
                );
            }
            info(
                ui,
                "Native mode uses the output resolution. Select Game to let the game manage rendering.",
            );
        }
        if self.page == 2 {
            info(
                ui,
                "F10 also exposes experimental settings. Their visual effects may vary.",
            );
        }
        ui.add(
            TextEdit::singleline(&mut self.search)
                .hint_text("Filter settings")
                .desired_width(264.),
        );
        let query = self.search.to_lowercase();
        let mut changed = false;
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            let mut found = false;
            for f in &self.fields {
                if f.page != self.page
                    || !(f.label.to_lowercase().contains(&query) || f.key.contains(&query))
                {
                    continue;
                }
                found = true;
                let k = f.key;
                let mut selected = self.p.values[k].clone();
                let mut choices = f.choices.clone();
                if k == "display_monitor"
                    && let Some(h) = &self.hw
                {
                    choices = vec!["default".into()];
                    choices.extend(h.screens.iter().map(|s| s.id.clone()));
                }
                if k == "upscaler_scale" {
                    choices = std::iter::once("default".into())
                        .chain((33..=100).map(|n| n.to_string()))
                        .collect();
                }
                let describe = |v: &str| match (k, v) {
                    ("upscaler", "off") => "Game".into(),
                    ("upscaler", "dlss")
                        if self
                            .hw
                            .as_ref()
                            .is_some_and(|h| h.vendor == 0x1002 && h.has("d4r")) =>
                    {
                        "DLSS via d4r".into()
                    }
                    (
                        "stretch" | "ds_triggers" | "ds_haptics" | "advisor" | "panel_small_detail",
                        "0",
                    ) => "Off".into(),
                    (
                        "stretch" | "ds_triggers" | "ds_haptics" | "advisor" | "panel_small_detail",
                        "1",
                    ) => "On".into(),
                    ("perf_overlay", "0") => "Hidden".into(),
                    ("perf_overlay", "1") => "Visible".into(),
                    _ => value(v),
                };
                let reason = |v: &str| {
                    self.hw
                        .as_ref()
                        .and_then(|h| h.reason(k, v, &self.p.values))
                };
                let row = ui.horizontal(|ui| {
                    ui.set_min_height(40.);
                    let width = (ui.available_width() - 204.).max(128.);
                    let mut label = LayoutJob::default();
                    label.append(&f.label, 0., TextFormat::simple(font(15.), PAPER));
                    if f.experimental {
                        label.append("   Experimental", 0., TextFormat::simple(font(12.), MUTED));
                    }
                    ui.allocate_ui_with_layout(
                        vec2(width, 28.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.add(Label::new(label).wrap());
                        },
                    );
                    let combo = ComboBox::from_id_salt(k)
                        .width(196.)
                        .selected_text(describe(&selected))
                        .show_ui(ui, |ui| {
                            for option in &choices {
                                let why = reason(option);
                                let r = ui.add_enabled(
                                    why.is_none(),
                                    Button::selectable(selected == *option, describe(option)),
                                );
                                if r.clicked() {
                                    selected = option.clone();
                                    ui.close();
                                }
                                if let Some(why) = why {
                                    r.on_disabled_hover_text(why);
                                }
                            }
                        });
                    focus(ui, &combo.response);
                    if combo.response.has_focus() && !Popup::is_any_open(ui.ctx()) {
                        let step = ui.input(|i| {
                            i.key_pressed(Key::ArrowRight) as isize
                                - i.key_pressed(Key::ArrowLeft) as isize
                        });
                        if step != 0 {
                            let start =
                                choices.iter().position(|v| v == &selected).unwrap_or(0) as isize;
                            if let Some(opt) = (1..=choices.len())
                                .map(|n| {
                                    &choices[(start + step * n as isize)
                                        .rem_euclid(choices.len() as isize)
                                        as usize]
                                })
                                .find(|v| reason(v).is_none())
                            {
                                selected = opt.clone();
                            }
                        }
                    }
                });
                if !f.about.is_empty() {
                    row.response.on_hover_text(&f.about);
                }
                if let Some(reason) = reason(&selected) {
                    ui.colored_label(WARN, reason);
                }
                if self.p.values[k] != selected {
                    self.p.values.insert(k.into(), selected);
                    if k == "upscaler_mode" {
                        self.p
                            .values
                            .insert("upscaler_scale".into(), "default".into());
                    }
                    changed = true;
                }
                rule(ui);
            }
            if !found {
                info(ui, "No matching settings");
            }
        });
        if changed {
            self.p.name = CUSTOM.into();
            self.change();
        }
    }
}
