//! One schema for launcher, F10 and profile imports. The current F10 files
//! always win after migration. No save-game directory is read or written.
mod extra;
mod file;

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, ensure};
use larp_game::settings::{Page, SETTINGS, Setting};

use extra::{EXTRA, Store};
use file::Ini;

pub const TITLE_ID: &str = "7952987A";
pub type Values = BTreeMap<String, String>;

#[derive(Clone, Debug)]
pub struct Field {
    pub key: &'static str,
    pub label: String,
    pub about: String,
    pub choices: Vec<String>,
    pub page: usize,
    pub experimental: bool,
}

fn settings() -> impl Iterator<Item = &'static Setting> {
    SETTINGS.iter().filter(|s| {
        !matches!(
            s.key,
            "desired_fps" | "graphics_quality_preset" | "texture_quality" | "sharpen_intensity"
        )
    })
}

pub fn catalog() -> Vec<Field> {
    // The launcher always uses the English definitions. The language setting
    // controls the in-game overlay independently of the launcher and OS.
    let rows = settings().map(|s| {
        let page = match s.key {
            "resolution" | "frame_rate" | "hud_scale" | "hud_placement" | "gamma" | "exposure"
            | "sync_interval" => 1,
            "upscaler" | "upscaler_sharpening" | "upscaler_mode" | "scaling_mode" | "taa" => 3,
            k if k.starts_with("neural_") => 3,
            "frame_generator" | "frame_generation" | "reflex" | "antilag2" => 4,
            "nvapi_cvv"
            | "async_compute_enabled"
            | "transfer_queues_enabled"
            | "texture_upgrades_a_frame" => 5,
            "first_person" | "language" => 8,
            _ => 2,
        };
        Field {
            key: s.key,
            label: match s.key {
                "language" => "In-game menu language",
                "neural_rendering" => "RedDuke neural rendering",
                _ => s.label,
            }
            .to_owned(),
            about: s.about.to_owned(),
            choices: std::iter::once("default".to_owned())
                .chain(s.choices.iter().map(|c| c.text.to_owned()))
                .collect(),
            experimental: s.page == Page::Untested || s.key.starts_with("neural_"),
            page,
        }
    });
    rows.chain(extra::fields()).collect()
}

fn empty() -> Values {
    let mut values: Values = settings()
        .map(|s| (s.key.to_owned(), "default".to_owned()))
        .collect();
    for (key, _, _, _, choices, _) in EXTRA {
        values.insert(
            (*key).to_owned(),
            choices.split_ascii_whitespace().next().unwrap().to_owned(),
        );
    }
    values
}

pub fn defaults() -> Values {
    let mut values = empty();
    for (key, value) in [
        ("resolution", "2560x1440"),
        ("frame_rate", "60"),
        ("upscaler", "fsr"),
        ("ds_triggers", "1"),
        ("upscaler_mode", "native"),
        ("frame_generation", "off"),
        ("motion_blur", "off"),
        ("motion_blur_scale", "1"),
        ("neural_rendering", "off"),
        ("neural_scale", "25%"),
        ("neural_passes", "1"),
        ("neural_style", "natural"),
        ("neural_skin_structure", "75%"),
    ] {
        values.insert(key.to_owned(), value.to_owned());
    }
    values
}

fn valid_extra(key: &str, value: &str, choices: &str) -> bool {
    if choices.split_ascii_whitespace().any(|c| c == value) {
        return true;
    }
    let number = if !value.starts_with('0') && value.bytes().all(|c| c.is_ascii_digit()) {
        value.parse::<u32>().ok()
    } else {
        None
    };
    match key {
        "display_monitor" => matches!(number, Some(1..)),
        "stream_budget" | "card_budget" => matches!(number, Some(1..=1_048_576)),
        "upscaler_scale" => matches!(number, Some(33..=100)),
        "fsr_fg_version" => {
            value.split('.').count() <= 3
                && value.split('.').all(|s| {
                    !s.is_empty() && s.len() <= 10 && s.bytes().all(|c| c.is_ascii_digit())
                })
        }
        _ => false,
    }
}

pub fn validate(values: &Values) -> Result<()> {
    let mut count = 0;
    for s in settings() {
        ensure!(
            values
                .get(s.key)
                .is_some_and(|v| v == "default" || s.choices.iter().any(|c| c.text == v)),
            "Missing or invalid F10 setting ({})",
            s.key
        );
        count += 1;
    }
    for &(key, _, _, _, choices, _) in EXTRA {
        ensure!(
            values
                .get(key)
                .is_some_and(|v| valid_extra(key, v, choices)),
            "Missing or invalid setting ({key})"
        );
    }
    ensure!(
        values.len() == count + EXTRA.len(),
        "Profile contains unknown settings"
    );
    Ok(())
}

/// The former language slot is no longer available. Migrate on read so
/// saving the profile also replaces the old token in the engine's INI.
pub(super) fn migrate_value<'a>(key: &str, value: &'a str) -> &'a str {
    if key == "language" && (value.eq_ignore_ascii_case("fr") || value.parse::<f64>() == Ok(2.0)) {
        "en"
    } else {
        value
    }
}

/// Retain the engine's resolution aliases and numeric INI representation.
fn parse(s: &Setting, value: &str) -> Option<&'static str> {
    if value.eq_ignore_ascii_case("default") {
        return Some("default");
    }
    let name = if s.key == "resolution" {
        match value.to_ascii_lowercase().as_str() {
            "2160p" | "4k" => "3840x2160",
            "1440p" => "2560x1440",
            "1080p" => "1920x1080",
            "936p" => "1664x936",
            "720p" => "1280x720",
            _ => value,
        }
    } else {
        value
    };
    s.choices
        .iter()
        .find(|c| c.text.eq_ignore_ascii_case(name))
        .or_else(|| {
            let n = name.parse::<f64>().ok()?;
            s.choices.iter().find(|c| (c.value - n).abs() < 1e-4)
        })
        .map(|c| c.text)
}

struct Files {
    picture: Ini,
    menu: Ini,
    options: Ini,
    launcher: Ini,
}

impl Files {
    fn open(root: &Path) -> Result<Self> {
        let data = root.join("data").join(TITLE_ID);
        Ok(Self {
            picture: Ini::open(data.join("settings.ini"))?,
            menu: Ini::open(data.join("menu_style.ini"))?,
            options: Ini::open(root.join("options.ini"))?,
            launcher: Ini::open(root.join("launcher-runtime.ini"))?,
        })
    }

    fn source(&mut self, store: Store) -> &mut Ini {
        match store {
            Store::Layer => &mut self.picture,
            Store::Menu => &mut self.menu,
            Store::Options => &mut self.options,
            Store::Launcher | Store::Env(_) => &mut self.launcher,
        }
    }
}

pub fn load(root: &Path) -> Result<Values> {
    let mut files = Files::open(root)?;
    let mut values = if files.picture.exists {
        empty()
    } else {
        defaults()
    };
    for (key, raw) in files.picture.entries() {
        if let Some(setting) = settings().find(|s| s.key == key)
            && let Some(value) = parse(setting, migrate_value(key, raw))
        {
            values.insert(key.to_owned(), value.to_owned());
        }
    }
    for &(key, _, store, _, choices, _) in EXTRA {
        if let Some(raw) = files.source(store).get(key) {
            let value = match (key, raw) {
                ("perf_overlay", "medium") => "1",
                _ => raw,
            };
            if valid_extra(key, value, choices) {
                values.insert(key.to_owned(), value.to_owned());
            }
        }
    }
    // The .cmd launchers pin the frame cap and optionally the stream budget.
    // Import once, then let F10 change either one, including back to default.
    if files.launcher.get("migrated") != Some("1") {
        if files.menu.get("ds_triggers").is_none() {
            values.insert("ds_triggers".into(), "1".into());
        }
        if (values["frame_rate"] == "default" || !files.picture.exists)
            && let Some(rate @ ("30" | "40" | "60")) = files.options.get("frame_rate")
        {
            values.insert("frame_rate".into(), rate.into());
        }
        if values["stream_budget"] == "default"
            && let Some(budget) = files.options.get("stream_budget")
            && valid_extra("stream_budget", budget, "")
        {
            values.insert("stream_budget".into(), budget.into());
        }
    }
    validate(&values)?;
    Ok(values)
}

pub fn series_s(root: &Path) -> Result<bool> {
    let path = root.join("data").join(TITLE_ID).join("menu_style.ini");
    Ok(Ini::open(path)?.get("console") == Some("series-s"))
}

pub fn save(root: &Path, values: &Values, series_s: bool) -> Result<()> {
    validate(values)?;
    let mut files = Files::open(root)?;
    // The CLI fixes the active console, but F10 displays its saved choice.
    files.menu.set(
        "",
        "console",
        if series_s { "series-s" } else { "series-x" },
    );
    for s in settings() {
        let value = &values[s.key];
        if value == "default" && files.picture.get(s.key).is_none() && s.key != "frame_rate" {
            continue;
        }
        if files.picture.get(s.key).and_then(|v| parse(s, v)) != Some(value.as_str()) {
            let section = if s.page == Page::Picture {
                "picture"
            } else {
                "untested"
            };
            files.picture.set(section, s.key, value);
        }
    }
    for &(key, _, store, _, choices, _) in EXTRA {
        let file = files.source(store);
        let value = &values[key];
        if file.get(key).is_none()
            && choices.split_ascii_whitespace().next() == Some(value.as_str())
        {
            continue;
        }
        file.set(if store == Store::Layer { "layer" } else { "" }, key, value);
    }
    if matches!(values["frame_rate"].as_str(), "30" | "40" | "60") {
        files.options.set("", "frame_rate", &values["frame_rate"]);
    }
    files
        .options
        .set("", "stream_budget", &values["stream_budget"]);
    files.launcher.set("", "migrated", "1");
    files.picture.save()?;
    files.menu.save()?;
    files.options.save()?;
    files.launcher.save()
}

pub fn environment(values: &Values) -> impl Iterator<Item = (&'static str, String)> + '_ {
    EXTRA
        .iter()
        .filter_map(move |&(key, _, store, _, choices, _)| {
            let Store::Env(name) = store else { return None };
            let value = &values[key];
            if choices.split_ascii_whitespace().next() == Some(value.as_str()) {
                return None;
            }
            let text = match value.as_str() {
                "on" => "1".into(),
                "off" => "0".into(),
                _ if key == "upscaler_scale" => {
                    format!("{:.2}", value.parse::<u32>().ok()? as f64 / 100.0)
                }
                _ => value.to_owned(),
            };
            Some((name, text))
        })
}
