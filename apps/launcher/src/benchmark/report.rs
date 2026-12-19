//! Render the runner's recorded values rather than recalculating frame statistics.
use anyhow::{Context, Result, ensure};
use std::{fs, path::PathBuf};
use windows::Data::Json::{JsonObject, JsonValueType};

pub struct Report {
    pub folder: PathBuf,
    pub console: &'static str,
    pub cache: Option<[[String; 2]; 2]>,
    pub ticks: u64,
    pub reason: Option<String>,
    pub metrics: Option<Measurements>,
}

pub struct Measurements {
    pub fps: f64,
    pub frames: u64,
    pub seconds: f64,
    pub coverage: f64,
    pub mean_ms: f64,
    pub peak_ms: f64,
    pub stalls: [u64; 3],
    pub lows: [Option<(f64, u64)>; 3],
    pub resources: [Option<(f64, f64)>; 4],
}

fn number(obj: &JsonObject, key: &str) -> Result<f64> {
    let n = obj.GetNamedNumber(&key.into())?;
    ensure!(n.is_finite() && n >= 0., "Invalid benchmark field {key}");
    Ok(n)
}

fn count(obj: &JsonObject, key: &str) -> Result<u64> {
    let n = number(obj, key)?;
    ensure!(
        n.fract() == 0. && n < 9_007_199_254_740_992.,
        "Invalid count for {key}"
    );
    Ok(n as u64)
}

impl Report {
    pub fn load(folder: PathBuf, series_s: bool, scored: bool) -> Result<Self> {
        let path = folder.join("result.json");
        ensure!(
            fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024),
            "Missing or invalid benchmark result.json"
        );
        Self::parse(&fs::read_to_string(path)?, folder, series_s, scored)
            .context("Cannot verify benchmark results")
    }

    fn parse(text: &str, folder: PathBuf, series_s: bool, scored: bool) -> Result<Self> {
        let r = JsonObject::Parse(&text.into())?;
        let console = if series_s { "series-s" } else { "series-x" };
        ensure!(
            count(&r, "version")? == 4
                && r.GetNamedString(&"scope".into())? == "prologue_with_boat"
                && count(&r, "automated_source_ticks")? == count(&r, "source_ticks")?
                && count(&r, "source_ticks")? > 0
                && r.GetNamedBoolean(&"automatic_shutdown".into())?
                && r.GetNamedString(&"console".into())? == console
                && r.GetNamedBoolean(&"comparable".into())? == scored
                && r.GetNamedBoolean(&"inputs_verified".into())?,
            "Benchmark report does not match the completed run"
        );
        let p = r.GetNamedObject(&"performance".into())?;
        let ticks = count(&r, "ticks")?;
        ensure!(ticks > 0, "Missing controller readings");
        let has_raw = r.HasKey(&"diagnostic_metrics".into())?;
        let (reason, metrics) = if scored {
            ensure!(!has_raw, "Ambiguous benchmark measurements");
            (None, Some(Measurements::parse(&p)?))
        } else {
            let reason = p.GetNamedString(&"reason".into())?.to_string();
            ensure!(
                p.GetNamedValue(&"rendered_fps".into())?.ValueType()? == JsonValueType::Null
                    && !reason.trim().is_empty()
                    && reason.len() <= 1024
                    && !reason.chars().any(char::is_control),
                "Invalid benchmark diagnostic"
            );
            let raw = if has_raw {
                let raw = r.GetNamedObject(&"diagnostic_metrics".into())?;
                Some(Measurements::parse(&raw)?)
            } else {
                None
            };
            (Some(reason), raw)
        };
        Ok(Self {
            folder,
            console: if series_s { "Series S" } else { "Series X" },
            cache: r.GetNamedObject(&"cache_reuse".into()).ok().map(|cache| {
                ["shaders", "pipelines"].map(|kind| {
                    ["startup", "replay"].map(|stage| {
                        cache_sample(&cache, stage, kind).unwrap_or_else(|_| "Unavailable".into())
                    })
                })
            }),
            ticks,
            reason,
            metrics,
        })
    }
}

fn cache_sample(cache: &JsonObject, stage: &str, kind: &str) -> Result<String> {
    let stage = cache.GetNamedObject(&stage.into())?;
    let item = stage.GetNamedObject(&kind.into())?;
    let reused = count(&item, "reused")?;
    let total = count(&item, "total")?;
    ensure!(reused <= total, "Inconsistent cache counts");
    if total == 0 {
        return Ok("No requests".into());
    }
    let percent = number(&item, "percent")?;
    ensure!(
        percent <= 100. && (percent - 100. * reused as f64 / total as f64).abs() <= 0.005001,
        "Inconsistent cache rate"
    );
    Ok(format!("{percent:.2}%  ·  {reused} / {total}"))
}

impl Measurements {
    fn parse(p: &JsonObject) -> Result<Self> {
        let lows = p.GetNamedObject(&"lows".into())?;
        let resources = p.GetNamedObject(&"resources".into())?;
        let fps = number(p, "rendered_fps")?;
        let frames = count(p, "frames")?;
        let seconds = number(p, "seconds")?;
        let coverage = number(p, "coverage_pct")?;
        let stalls = [count(p, "ge50")?, count(p, "ge100")?, count(p, "ge500")?];
        ensure!(
            fps > 0.
                && frames > 0
                && seconds > 0.
                && (90.0..=100.1).contains(&coverage)
                && frames >= stalls[0]
                && stalls[0] >= stalls[1]
                && stalls[1] >= stalls[2],
            "Incomplete frame measurements"
        );
        Ok(Self {
            fps,
            frames,
            seconds,
            coverage,
            stalls,
            mean_ms: number(p, "mean_ms")?,
            peak_ms: number(p, "max_ms")?,
            lows: ["1%", "0.1%", "0.01%"].map(|key| {
                let v = lows.GetNamedObject(&key.into()).ok()?;
                Some((number(&v, "fps").ok()?, count(&v, "frames").ok()?))
            }),
            resources: [
                "cpu_process_pct",
                "gpu_busy_pct",
                "vram_local_mib",
                "ram_working_set_mib",
            ]
            .map(|key| {
                let v = resources.GetNamedObject(&key.into()).ok()?;
                Some((number(&v, "mean").ok()?, number(&v, "peak").ok()?))
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = r#"{"version":4,"scope":"prologue_with_boat","console":"series-s",
        "comparable":true,"inputs_verified":true,"automatic_shutdown":true,"ticks":32944,
        "source_ticks":32966,"automated_source_ticks":32966,
        "cache_reuse":{"startup":{"shaders":{"reused":97,"total":100,"percent":97}},
        "replay":{"shaders":{"reused":0,"total":0,"percent":null},
        "pipelines":{"reused":4,"total":3,"percent":100}}},
        "performance":{"rendered_fps":59.81,"frames":5981,"seconds":100,"coverage_pct":99.8,
        "mean_ms":16.72,"max_ms":191,"ge50":6,"ge100":1,"ge500":0,
        "lows":{"1%":{"fps":36.75,"frames":60}},
        "resources":{"cpu_process_pct":{"mean":12,"peak":44},"gpu_busy_pct":null}}}"#;
    #[test]
    fn report_preserves_optional_counters_and_separates_cache_phases() {
        let p = Report::parse(SAMPLE, PathBuf::new(), true, true).unwrap();
        assert_eq!(p.console, "Series S");
        let cache = p.cache.unwrap();
        assert_eq!(cache[0], ["97.00%  ·  97 / 100", "No requests"]);
        assert_eq!(cache[1], ["Unavailable", "Unavailable"]);
        assert!(p.reason.is_none());
        let p = p.metrics.unwrap();
        assert_eq!(p.lows, [Some((36.75, 60)), None, None]);
        assert_eq!(p.stalls, [6, 1, 0]);
        assert_eq!(p.resources, [Some((12., 44.)), None, None, None]);
    }
    #[test]
    fn never_score_incomplete_wrong_profile_or_invalid_runs() {
        assert!(Report::parse(SAMPLE, PathBuf::new(), false, true).is_err());
        for (from, to) in [
            ("true", "false"),
            ("99.8", "84"),
            ("with_boat", "before_boat"),
            (
                "\"automated_source_ticks\":32966",
                "\"automated_source_ticks\":31299",
            ),
            (
                "\"automatic_shutdown\":true",
                "\"automatic_shutdown\":false",
            ),
            ("59.81", "null"),
            ("5981", "0"),
            ("\"version\":4", "\"version\":3"),
        ] {
            assert!(Report::parse(&SAMPLE.replace(from, to), PathBuf::new(), true, true).is_err());
        }
    }

    #[test]
    fn diagnostic_requires_matching_status_and_cannot_supply_a_score() {
        let text = SAMPLE.replace("\"comparable\":true", "\"comparable\":false").replace(
            "\"performance\":",
            r#""performance":{"rendered_fps":null,"reason":"Late checkpoint"},"diagnostic_metrics":"#,
        );
        let parse = |s: &str| Report::parse(s, PathBuf::new(), true, false);
        let p = parse(&text).unwrap();
        assert_eq!(p.reason.as_deref(), Some("Late checkpoint"));
        assert_eq!(p.metrics.unwrap().fps, 59.81);
        let (head, _) = text.split_once(",\"diagnostic_metrics\"").unwrap();
        assert!(parse(&format!("{head}}}")).unwrap().metrics.is_none());
        assert!(parse(SAMPLE).is_err());
        assert!(Report::parse(&text, PathBuf::new(), true, true).is_err());
        assert!(Report::parse(&text, PathBuf::new(), false, false).is_err());
        for (from, to) in [
            ("null", "42"),
            ("Late checkpoint", ""),
            ("99.8", "85"),
            ("\"inputs_verified\":true", "\"inputs_verified\":false"),
        ] {
            assert!(parse(&text.replace(from, to)).is_err());
        }
    }
}
