mod bench;
mod pages;

use crate::{
    art::{self, INK, ROSE},
    benchmark::{Mode, Report},
    hardware::Hardware,
    jobs::{self, Event, Job, Progress, Task},
    native,
    profiles::{self, CUSTOM, Profiles},
    settings::{self, Field},
};
use eframe::egui::*;
use eframe::egui::{self, text::LayoutJob};
use std::{
    fs,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

const BENCHMARK: usize = 10;
const PAGES: [&str; 11] = [
    "Home",
    "Display",
    "Graphics",
    "Upscaling",
    "Frame Generation",
    "Performance",
    "Shaders and pipelines",
    "Profiles",
    "Advanced settings",
    "Diagnostics",
    "Benchmark",
];
const PAPER: Color32 = Color32::from_rgb(245, 242, 248);
const TEXT: Color32 = Color32::from_rgb(193, 187, 201);
const MUTED: Color32 = Color32::from_rgb(157, 150, 167);
const SIDE: Color32 = Color32::from_rgb(21, 19, 26);
const RAISED: Color32 = Color32::from_rgb(41, 37, 48);
const LINE: Color32 = Color32::from_rgb(50, 46, 56);
const WARN: Color32 = Color32::from_rgb(255, 172, 140);

fn font(size: f32) -> FontId {
    FontId::proportional(size)
}
fn title(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("heading".into()))
}
fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut heading = fonts.families[&FontFamily::Proportional].clone();
    if let Some(dir) = std::env::var_os("WINDIR") {
        for (name, list) in [
            (
                "segoeui",
                fonts.families.get_mut(&FontFamily::Proportional).unwrap(),
            ),
            ("seguisb", &mut heading),
        ] {
            if let Ok(bytes) = fs::read(PathBuf::from(&dir).join(format!("Fonts/{name}.ttf"))) {
                fonts.font_data.insert(
                    name.into(),
                    std::sync::Arc::new(FontData::from_owned(bytes)),
                );
                list.insert(0, name.into());
            }
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("heading".into()), heading);
    ctx.set_fonts(fonts);
    let mut style = Style::default();
    style.visuals = Visuals::dark();
    style.visuals.override_text_color = Some(PAPER);
    style.visuals.panel_fill = INK;
    style.visuals.window_fill = SIDE;
    style.visuals.extreme_bg_color = SIDE;
    style.visuals.selection.bg_fill = Color32::from_rgb(112, 53, 85);
    style.visuals.selection.stroke = Stroke::new(1.5_f32, ROSE);
    style.visuals.widgets.inactive.bg_fill = RAISED;
    style.visuals.widgets.inactive.weak_bg_fill = RAISED;
    style.visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    style.visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    style.visuals.widgets.active.corner_radius = CornerRadius::same(8);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(58, 51, 66);
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, MUTED);
    style.visuals.widgets.active.bg_stroke = Stroke::new(1_f32, ROSE);
    style.spacing.item_spacing = vec2(8., 8.);
    style.spacing.button_padding = vec2(12., 8.);
    style.spacing.interact_size.y = 32.;
    style.animation_time = 0.11;
    style.text_styles.insert(TextStyle::Body, font(15.));
    style.text_styles.insert(TextStyle::Button, font(15.));
    ctx.set_style(style);
}

fn focus(ui: &Ui, r: &Response) {
    if r.has_focus() {
        ui.painter().rect_stroke(
            r.rect.expand(2.),
            8,
            Stroke::new(1.5_f32, ROSE),
            StrokeKind::Inside,
        );
        if r.gained_focus() {
            r.scroll_to_me(Some(Align::Center));
        }
    }
}
fn button(ui: &mut Ui, label: &str, primary: bool) -> Response {
    let b =
        Button::new(
            RichText::new(label)
                .font(title(15.))
                .color(if primary { INK } else { PAPER }),
        )
        .min_size(vec2(0., 40.))
        .corner_radius(8);
    let r = ui.add(if primary { b.fill(ROSE) } else { b });
    focus(ui, &r);
    r
}
fn info(ui: &mut Ui, s: impl Into<String>) {
    ui.label(RichText::new(s).size(14.).color(TEXT));
}
fn heading(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).font(title(20.)));
}
fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().rect_filled(r, 0, LINE);
}
fn value(v: &str) -> String {
    match v {
        "default" => "Default",
        "off" => "Off",
        "on" => "On",
        "native" => "Native",
        "quality" => "Quality",
        "balanced" => "Balanced",
        "ultra quality" => "Ultra quality",
        "performance" => "Performance",
        "ultra performance" => "Ultra performance",
        "fsr" => "AMD FSR",
        "dlss" => "NVIDIA DLSS",
        "dittosr" => "DittoSR",
        "xess" => "Intel XeSS FG",
        "mvfg" => "LARP MVFG",
        "ditto" => "Ditto FG",
        "windowed" => "Windowed",
        "borderless" => "Borderless",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "ultra" => "Ultra",
        "full" => "Full",
        "1 level down" => "−1 level",
        "2 levels down" => "−2 levels",
        "auto" => "Automatic",
        "2x" => "2×",
        "3x" => "3×",
        "4x" => "4×",
        "5x" => "5×",
        "6x" => "6×",
        _ if v.len() > 6 && v.contains('x') && v.as_bytes()[0].is_ascii_digit() => {
            return v.replace('x', " × ");
        }
        _ => v,
    }
    .into()
}

pub struct Launcher {
    root: PathBuf,
    game: PathBuf,
    build: String,
    p: Profiles,
    hw: Option<Hardware>,
    fields: Vec<Field>,
    page: usize,
    job: Option<Job>,
    progress: Progress,
    elapsed: Duration,
    status: String,
    error: bool,
    pad: mpsc::Receiver<Key>,
    name: String,
    search: String,
    confirm: Option<Task>,
    close_pending: bool,
    dirty: Option<Instant>,
    unsaved: bool,
    initial_focus: bool,
    cache_seen: bool,
    report: String,
    result: Option<Box<Report>>,
}

impl Launcher {
    pub fn new(ctx: &Context, root: PathBuf, p: Profiles) -> Self {
        setup(ctx);
        let game = fs::read_to_string(root.join("game-dir.txt"))
            .ok()
            .and_then(|s| {
                s.lines().next().map(|l| {
                    PathBuf::from(l.trim_start_matches('\u{feff}').trim().trim_matches('"'))
                })
            })
            .unwrap_or_default();
        let build = fs::read_to_string(root.join("BUILD.txt"))
            .unwrap_or_default()
            .lines()
            .find_map(|s| s.strip_prefix("Source commit "))
            .map(|s| s.chars().take(8).collect())
            .unwrap_or_else(|| "local".into());
        let job = Some(Job::spawn(ctx, &root, &game, &p, Task::Detect));
        let cache_seen = root.join("cache/pipelines/created-pipelines.bin").is_file();
        Self {
            root,
            game,
            build,
            p,
            hw: None,
            fields: settings::catalog(),
            page: 0,
            job,
            progress: Progress::default(),
            elapsed: Duration::ZERO,
            status: String::new(),
            error: false,
            pad: native::pad(ctx.clone()),
            name: String::new(),
            search: String::new(),
            confirm: None,
            close_pending: false,
            dirty: None,
            unsaved: false,
            initial_focus: true,
            cache_seen,
            report: String::new(),
            result: None,
        }
    }
    fn change(&mut self) {
        self.dirty = Some(Instant::now());
        self.progress = Progress::default();
        self.elapsed = Duration::ZERO;
        self.status.clear();
        self.error = false;
    }
    fn save(&mut self) -> bool {
        if (self.dirty.take().is_some() || self.unsaved)
            && let Err(e) = self.p.save(&self.root)
        {
            self.unsaved = true;
            self.fail(format!(
                "Could not save your settings · {}",
                crate::message(&e)
            ));
            return false;
        }
        self.unsaved = false;
        true
    }
    fn fail(&mut self, msg: String) {
        self.status = msg;
        self.error = true;
    }
    fn page(&mut self, index: usize) {
        if self.page != index {
            self.page = index;
            self.search.clear();
            self.initial_focus = true;
        }
    }
    fn start(&mut self, ctx: &Context, task: Task) {
        if self.job.is_some() || !self.save() {
            return;
        }
        if matches!(task, Task::Benchmark(_)) {
            if self.game.as_os_str().is_empty() {
                self.start(ctx, Task::Folder);
                return;
            }
            self.result = None;
            self.page(BENCHMARK);
        }
        if task.preparation() || task == Task::Play {
            if task == Task::Verify && self.p.values["warm_manifest"] == "off" {
                self.fail(
                    "Enable the pipeline manifest in Advanced settings to verify the cache.".into(),
                );
                return;
            }
            if self.game.as_os_str().is_empty() {
                self.start(ctx, Task::Folder);
                return;
            }
            if let Some(h) = &self.hw {
                if h.dxr == Some(0)
                    && let Some(reason) = h.problem.clone()
                {
                    self.fail(reason);
                    return;
                }
                for key in [
                    "upscaler",
                    "frame_generator",
                    "frame_generation",
                    "neural_rendering",
                    "hdr",
                ] {
                    if key == "frame_generator" && self.p.values["frame_generation"] == "off" {
                        continue;
                    }
                    if let Some(reason) = h.reason(key, &self.p.values[key], &self.p.values) {
                        self.fail(reason.into());
                        return;
                    }
                }
            }
        }
        if task.preparation() {
            self.page(6);
            self.progress = Progress::default();
            self.elapsed = Duration::ZERO;
        }
        self.error = false;
        self.status = match task {
            Task::Benchmark(Mode::Check) => "Checking benchmark setup…",
            Task::Benchmark(Mode::Run) => "Starting the prologue…",
            Task::Play => "Starting the game",
            Task::Install => "Installing d4r · See logs/d4r-install.log",
            Task::Check => "Checking files",
            Task::Folder | Task::Import => "Waiting for selection",
            Task::Apply => "Applying settings",
            _ => "",
        }
        .into();
        self.job = Some(Job::spawn(ctx, &self.root, &self.game, &self.p, task));
    }
    fn poll(&mut self, ctx: &Context) {
        while let Some(job) = self.job.as_mut() {
            let event = match job.rx.try_recv() {
                Ok(e) => e,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => Event::End(Err(anyhow::anyhow!("Task stopped without a result"))),
            };
            if job.task.preparation() && !job.playing {
                self.elapsed = job.start.elapsed();
            }
            match event {
                Event::BenchStatus(line) => self.status = line,
                Event::BenchResult(result) => self.result = Some(result),
                Event::Hardware(hw) => self.hw = Some(hw),
                Event::Folder(game) => {
                    self.game = game;
                    self.change();
                }
                Event::Import(v) => {
                    self.p.values = v;
                    self.p.name = CUSTOM.into();
                    self.change();
                }
                Event::Applied(p) => self.p = *p,
                Event::Update(p) => {
                    self.cache_seen = p.total != 0 || p.done != 0;
                    self.progress = p;
                }
                Event::Started => {
                    job.playing = true;
                    self.status = "Game running · You can close this window".into();
                    if self.p.close || self.close_pending {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                Event::Exited(v) => {
                    self.p.merge(v);
                    self.p.good = Some((self.p.series_s, self.p.values.clone()));
                    self.dirty = Some(Instant::now());
                    self.save();
                }
                Event::End(r) => {
                    if job.task == Task::Detect && self.page == 0 {
                        self.initial_focus = true;
                    }
                    if r.is_ok()
                        && matches!(job.task, Task::PreparePlay | Task::Prepare | Task::Rebuild)
                        && self.progress.phase == "empty"
                        && self.progress.missing == 0
                        && !job.stop.requested()
                        && !self.close_pending
                    {
                        self.confirm = Some(Task::Discover(job.task == Task::PreparePlay));
                    }
                    let benchmark_finished = matches!(job.task, Task::Benchmark(_));
                    self.job = None;
                    if benchmark_finished {
                        self.page(BENCHMARK);
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ));
                    }
                    match r {
                        Ok(s) => {
                            if !self.error {
                                self.status = s;
                            }
                        }
                        Err(e) => self.fail(crate::message(&e)),
                    }
                    if self.close_pending {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
            }
        }
    }
    fn nav(&mut self, ui: &mut Ui) {
        ui.add_space(16.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
        art::mark(ui.painter(), r.left_center() + vec2(8., -12.));
        ui.painter().text(
            r.left_center() + vec2(60., -1.),
            Align2::LEFT_CENTER,
            "LARP AMZ",
            title(24.),
            PAPER,
        );
        ui.add_space(16.);
        ui.spacing_mut().item_spacing.y = 4.;
        for (i, label) in PAGES.iter().enumerate() {
            if i == 6 || i == 8 {
                ui.add_space(8.);
                rule(ui);
                ui.add_space(8.);
            }
            let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::click());
            let active = i == self.page;
            if active && i != 0 && self.initial_focus {
                res.request_focus();
            }
            let c = if active { PAPER } else { TEXT };
            if active || res.hovered() {
                ui.painter().rect_filled(r, 8, RAISED);
            }
            if active {
                ui.painter().rect_filled(
                    Rect::from_center_size(r.left_center() + vec2(2., 0.), vec2(3., 16.)),
                    2,
                    ROSE,
                );
            }
            art::glyph(
                ui.painter(),
                r.left_center() + vec2(24., 0.),
                i,
                if active { ROSE } else { TEXT },
            );
            ui.painter().text(
                r.left_center() + vec2(44., -1.),
                Align2::LEFT_CENTER,
                *label,
                font(15.),
                c,
            );
            focus(ui, &res);
            if res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.page(i);
            }
        }
        ui.add_space((ui.available_height() - 84.).max(20.));
        ui.label(
            RichText::new(format!(
                "  v{}   /   {}",
                env!("CARGO_PKG_VERSION"),
                self.build
            ))
            .color(MUTED)
            .size(13.),
        );
        ui.label(
            RichText::new("  PgUp / PgDn    ·    LB / RB")
                .color(MUTED)
                .size(13.),
        );
    }
}

impl eframe::App for Launcher {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut RawInput) {
        for key in self.pad.try_iter() {
            if !raw.focused {
                continue;
            }
            let key = if ctx.memory(|m| m.focused().is_none())
                && matches!(
                    key,
                    Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
                ) {
                Key::Tab
            } else {
                key
            };
            for pressed in [true, false] {
                raw.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
        }
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            // The runner writes progress to our pipe until its archive is safe.
            // Closing the reader early can interrupt the replay or lose results.
            if self
                .job
                .as_ref()
                .is_some_and(|j| matches!(j.task, Task::Benchmark(_)))
            {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.status =
                    "Benchmark in progress · Minimize this window until the run finishes.".into();
            } else if let Some(j) = &self.job
                && !j.playing
                && (j.task.preparation()
                    || matches!(j.task, Task::Install | Task::Play | Task::Apply))
            {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.close_pending = true;
                if j.task.preparation() {
                    j.stop.cancel();
                }
            } else if !self.save() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
        }
        if self.confirm.is_none() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::PageDown)) {
                self.page((self.page + 1) % PAGES.len());
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::PageUp)) {
                self.page((self.page + PAGES.len() - 1) % PAGES.len());
            }
            if ctx.input(|i| i.key_pressed(Key::Escape)) && !Popup::is_any_open(ctx) {
                self.page(0);
            }
        }
        let sidebar = if ctx.content_rect().width() < 940. {
            212.
        } else {
            240.
        };
        SidePanel::left("sections")
            .exact_width(sidebar)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(SIDE)
                    .inner_margin(Margin::symmetric(12, 0)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt("nav")
                    .show(ui, |ui| self.nav(ui));
            });
        if !self.status.is_empty() {
            TopBottomPanel::bottom("status")
                .frame(
                    Frame::new()
                        .fill(RAISED)
                        .inner_margin(Margin::symmetric(24, 12)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(&self.status)
                            .color(if self.error { WARN } else { PAPER })
                            .size(14.),
                    );
                    if self.unsaved {
                        ui.horizontal(|ui| {
                            if ui.button("Retry").clicked() && self.save() {
                                self.status.clear();
                                self.error = false;
                            }
                            if ui.button("Close without saving").clicked() {
                                self.unsaved = false;
                                self.dirty = None;
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        });
                    }
                });
        }
        CentralPanel::default()
            .frame(Frame::new().fill(INK))
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt(self.page)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.page == 0 {
                            self.home(ui);
                        } else {
                            Frame::new().inner_margin(28).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(PAGES[self.page]).font(title(32.)));
                                ui.add_space(8.);
                                match self.page {
                                    6 => self.preparation(ui),
                                    7 => self.profiles(ui),
                                    BENCHMARK => self.benchmark(ui),
                                    _ => {
                                        if self.page == 9 {
                                            self.diagnostics(ui);
                                        }
                                        self.options(ui);
                                    }
                                }
                            });
                        }
                    });
            });
        if let Some(task) = self.confirm {
            let modal=Modal::new(Id::new("confirm")).show(ctx,|ui|{
                ui.set_width(400.);
                let (title,details)=match task {
                    Task::Install=>("Prepare d4r","The installer will download about 273 MiB, verify the archive and prepare model M for this GPU."),
                    Task::Discover(_)=>("Discover initial pipelines","The catalog is empty. This experimental step starts the game, waits for the menu and closes the game. A test PC restarted unexpectedly during a cold run. The cause is unknown. To skip discovery, select Cancel and then Play."),
                    _=>("Rebuild pipelines","Each known pipeline will be replaced after it compiles successfully. Your saves and other caches will stay intact."),
                };
                heading(ui,title);
                info(ui,details);
                ui.horizontal(|ui|{
                    if button(ui,"Cancel",false).clicked(){self.confirm=None;}
                    if button(ui,"Continue",true).clicked(){self.confirm=None;self.start(ctx,task);}
                });
            });
            if modal.should_close() {
                self.confirm = None;
            }
        }
        if let Some(t) = self.dirty {
            let delay = Duration::from_millis(250);
            if t.elapsed() >= delay {
                self.save();
            } else {
                ctx.request_repaint_after(delay.saturating_sub(t.elapsed()));
            }
        }
        self.initial_focus = false;
    }
}
