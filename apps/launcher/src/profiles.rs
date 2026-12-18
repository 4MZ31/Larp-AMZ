use crate::settings::{self, Values};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub const PRESETS: [&str; 4] = ["Performance", "Balanced", "Quality", "Maximum Quality"];
pub const CUSTOM: &str = "Custom";

pub fn preset(index: usize, values: &mut Values) {
    for (key, value) in [
        ("upscaler", "fsr"),
        (
            "upscaler_mode",
            ["performance", "balanced", "quality", "native"][index],
        ),
        ("upscaler_scale", "default"),
        (
            "texture_detail",
            ["1 level down", "full", "full", "full"][index],
        ),
        ("frame_generation", "off"),
        ("motion_blur", "off"),
    ] {
        values.insert(key.into(), value.into());
    }
}

pub fn recommended(vram_mib: usize) -> usize {
    match vram_mib {
        0..8192 => 0,
        8192..12288 => 1,
        _ => 2,
    }
}

pub fn atomic(path: &Path, contents: &str) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp).context("Cannot create a temporary profile file")?;
    use std::io::Write;
    let result = (|| -> std::io::Result<()> {
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.with_context(|| format!("Cannot save {}", path.display()))
}

pub fn encode(v: &Values) -> String {
    v.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

pub fn decode(text: &str) -> Result<Values> {
    let mut values = Values::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let (key, value) = line.split_once('=').context("Invalid profile line")?;
        let value = settings::migrate_value(key, value);
        ensure!(
            values.insert(key.to_owned(), value.to_owned()).is_none(),
            "Duplicate setting"
        );
    }
    let mut complete = settings::defaults();
    ensure!(
        !values.is_empty() && values.keys().all(|k| complete.contains_key(k)),
        "Empty profile or unknown settings"
    );
    complete.extend(values);
    settings::validate(&complete)?;
    Ok(complete)
}

pub fn valid_name(name: &str) -> bool {
    safe_name(name) && !PRESETS.contains(&name) && name != CUSTOM
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.chars().count() <= 40
        && !name.contains(['[', ']', '='])
        && !name.chars().any(char::is_control)
}

// User names never become paths. Exports stay in the launcher's directory.
#[derive(Clone)]
pub struct Profiles {
    pub values: Values,
    pub series_s: bool,
    pub close: bool,
    pub name: String,
    pub saved: BTreeMap<String, Values>,
    pub good: Option<(bool, Values)>,
    other: Option<(String, Values)>,
    applied: Values,
    applied_s: bool,
}

impl Profiles {
    pub fn open(root: &Path) -> Result<Self> {
        let current = settings::load(root)?;
        let applied_s = settings::series_s(root)?;
        let mut p = Self {
            values: current.clone(),
            series_s: applied_s,
            applied_s,
            close: false,
            name: CUSTOM.into(),
            saved: BTreeMap::new(),
            good: None,
            other: None,
            applied: current.clone(),
        };
        let path = root.join("launcher/profiles.ini");
        if path.try_exists().context("Cannot access profiles.ini")? {
            let src = fs::read_to_string(path)
                .context("Cannot read profiles.ini")?
                .replace("\r\n", "\n");
            let mut blocks = src.split("\n[");
            let mut header = blocks.next().unwrap().lines();
            p.series_s = header.next() == Some("S");
            p.close = header.next() == Some("close");
            p.name = header.next().context("Missing active profile")?.to_owned();
            for block in blocks {
                let (name, body) = block.split_once("]\n").context("Invalid profile section")?;
                let v = decode(body)?;
                match name {
                    "@current" => p.values = v,
                    "@last-s" | "@last-x" => p.good = Some((name == "@last-s", v)),
                    // Early profiles used the console recorded in menu_style.ini.
                    "@applied" => p.applied = v,
                    "@applied-s" | "@applied-x" => {
                        p.applied_s = name == "@applied-s";
                        p.applied = v;
                    }
                    name if name.starts_with("@other:") => {
                        p.other = Some((name[7..].to_string(), v))
                    }
                    name if name.starts_with("profile:") && safe_name(&name[8..]) => {
                        p.saved.insert(name[8..].into(), v);
                    }
                    _ => anyhow::bail!("Unknown profile entry"),
                }
            }
            p.migrate_names();
            p.merge(current);
        }
        Ok(p)
    }

    fn migrate_names(&mut self) {
        // A saved name may now clash with an English preset. Preserve both
        // profiles and update the references on both consoles.
        for name in PRESETS.into_iter().chain([CUSTOM]) {
            if let Some(values) = self.saved.remove(name) {
                let mut suffix = 1;
                let mut new_name = format!("{name} ({suffix})");
                while self.saved.contains_key(&new_name) {
                    suffix += 1;
                    new_name = format!("{name} ({suffix})");
                }
                if self.name == name {
                    self.name = new_name.clone();
                }
                if let Some((other, _)) = &mut self.other
                    && other == name
                {
                    *other = new_name.clone();
                }
                self.saved.insert(new_name, values);
            }
        }
        // Older versions stored localized labels. Identify those presets
        // by their values, leaving user-defined names untouched.
        let migrate = |name: &mut String, values: &Values| {
            if name == CUSTOM || PRESETS.contains(&name.as_str()) || self.saved.contains_key(name) {
                return;
            }
            *name = PRESETS
                .iter()
                .enumerate()
                .find_map(|(i, label)| {
                    let mut candidate = values.clone();
                    preset(i, &mut candidate);
                    (candidate == *values).then_some(*label)
                })
                .unwrap_or(CUSTOM)
                .to_owned();
        };
        migrate(&mut self.name, &self.values);
        if let Some((name, values)) = &mut self.other {
            migrate(name, values);
        }
    }

    // Only changes made since the last F10 snapshot supersede unsent edits.
    pub fn merge(&mut self, current: Values) {
        let (name, values) = if self.series_s == self.applied_s {
            (&mut self.name, &mut self.values)
        } else {
            let (n, v) = self
                .other
                .get_or_insert_with(|| (CUSTOM.into(), self.applied.clone()));
            (n, v)
        };
        for (k, v) in &current {
            if self.applied.get(k) != Some(v) && values.get(k) != Some(v) {
                values.insert(k.clone(), v.clone());
                *name = CUSTOM.into();
            }
        }
        self.applied = current;
    }
    pub fn switch(&mut self) {
        let other = self
            .other
            .take()
            .unwrap_or_else(|| (self.name.clone(), self.values.clone()));
        self.other = Some((
            std::mem::replace(&mut self.name, other.0),
            std::mem::replace(&mut self.values, other.1),
        ));
        self.series_s = !self.series_s;
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        let mut text = format!(
            "{}\n{}\n{}\n",
            if self.series_s { "S" } else { "X" },
            if self.close { "close" } else { "stay" },
            self.name
        );
        let mut add = |name: &str, v: &Values| {
            text.push_str(&format!("[{name}]\n{}", encode(v)));
        };
        add("@current", &self.values);
        add(
            if self.applied_s {
                "@applied-s"
            } else {
                "@applied-x"
            },
            &self.applied,
        );
        if let Some((name, v)) = &self.other {
            add(&format!("@other:{name}"), v);
        }
        if let Some((series_s, v)) = &self.good {
            add(if *series_s { "@last-s" } else { "@last-x" }, v);
        }
        for (name, v) in &self.saved {
            add(&format!("profile:{name}"), v);
        }
        fs::create_dir_all(root.join("launcher")).context("Cannot create the launcher folder")?;
        atomic(&root.join("launcher/profiles.ini"), &text)
    }
    pub fn apply(&mut self, root: &Path) -> Result<()> {
        settings::validate(&self.values)?;
        settings::save(root, &self.values, self.series_s)?;
        self.applied = settings::load(root)?;
        self.applied_s = self.series_s;
        self.save(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_valid_values_can_be_imported() {
        for invalid in [
            "",
            "LARP_EVIL=1",
            "frame_rate=0",
            "frame_rate=30\nframe_rate=40",
            "profile=../",
        ] {
            assert!(decode(invalid).is_err(), "{invalid}");
        }
        assert!(!valid_name("new\n[@current]"));
        let mut v = settings::defaults();
        for index in 0..PRESETS.len() {
            preset(index, &mut v);
            assert_eq!(decode(&encode(&v)).unwrap(), v);
        }
    }
    #[test]
    fn legacy_names_migrate_without_losing_saved_profiles() {
        let root = std::env::temp_dir().join(format!("larp-names-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut p = Profiles::open(&root).unwrap();
        p.name = "Legacy preset".into();
        preset(1, &mut p.values);
        p.switch();
        p.name = "Quality".into();
        preset(0, &mut p.values);
        p.saved.insert(p.name.clone(), p.values.clone());
        p.saved.insert("Quality (1)".into(), settings::defaults());
        p.save(&root).unwrap();
        let mut q = Profiles::open(&root).unwrap();
        assert_eq!(q.name, "Quality (2)");
        assert_eq!(q.saved["Quality (2)"], p.values);
        assert_eq!(q.saved["Quality (1)"], settings::defaults());
        q.switch();
        assert_eq!(q.name, "Balanced");
        q.save(&root).unwrap();
        assert_eq!(Profiles::open(&root).unwrap().saved, q.saved);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn round_trip_per_console_and_reconcile_f10() {
        let root = std::env::temp_dir().join(format!("larp-profiles-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut p = Profiles::open(&root).unwrap();
        let x = p.values.clone();
        p.switch();
        preset(0, &mut p.values);
        p.saved.insert("Sunset №1".into(), p.values.clone());
        p.good = Some((false, x.clone()));
        p.save(&root).unwrap();
        let q = Profiles::open(&root).unwrap();
        assert_eq!(q.good.as_ref(), Some(&(false, x.clone())));
        assert_eq!(q.values, q.saved["Sunset №1"]);
        assert!(q.series_s);
        let path = root.join("launcher/profiles.ini");
        let old = fs::read_to_string(&path)
            .unwrap()
            .replace("[@applied-x]", "[@applied]");
        fs::write(&path, old).unwrap();
        // F10 still belongs to X. Switching to S did not launch it.
        let mut f = q.applied.clone();
        f.insert("frame_rate".into(), "40".into());
        settings::save(&root, &f, false).unwrap();
        let mut q = Profiles::open(&root).unwrap();
        assert_eq!(q.values["frame_rate"], "60");
        q.switch();
        assert_eq!(q.values["frame_rate"], "40");
        q.switch();
        q.apply(&root).unwrap();
        let mut f = q.applied.clone();
        f.insert("frame_rate".into(), "30".into());
        q.merge(f);
        assert_eq!(q.values["frame_rate"], "30");
        assert_eq!(q.values["upscaler_mode"], "performance");
        q.switch();
        assert_eq!(q.values["frame_rate"], "40");
        assert_eq!(q.values["upscaler_mode"], x["upscaler_mode"]);
        fs::remove_dir_all(root).unwrap();
    }
}
