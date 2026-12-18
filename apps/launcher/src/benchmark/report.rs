//! Render the runner's recorded values rather than recalculating frame statistics.
use anyhow::{Context, Result, ensure};
use std::{fs, path::PathBuf};
use windows::Data::Json::JsonObject;

pub struct Report {
    pub folder: PathBuf,
    pub console: &'static str,
    pub automatic_shutdown: bool,
    pub fps: f64,
    pub frames: u64,
    pub seconds: f64,
    pub coverage: f64,
    pub ticks: u64,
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
    pub fn load(folder: PathBuf, series_s: bool) -> Result<Self> {
        let path = folder.join("result.json");
        ensure!(
            fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024),
            "Missing or invalid benchmark result.json"
        );
        Self::parse(&fs::read_to_string(path)?, folder, series_s)
            .context("Cannot verify benchmark results")
    }

    fn parse(text: &str, folder: PathBuf, series_s: bool) -> Result<Self> {
        let r = JsonObject::Parse(&text.into())?;
        let console = if series_s { "series-s" } else { "series-x" };
        ensure!(
            count(&r, "version")? == 3
                && r.GetNamedString(&"scope".into())? == "prologue_before_boat"
                && r.GetNamedString(&"console".into())? == console
                && r.GetNamedBoolean(&"comparable".into())?
                && r.GetNamedBoolean(&"inputs_verified".into())?,
            "Unsupported or non-comparable run"
        );
        let p = r.GetNamedObject(&"performance".into())?;
        let lows = p.GetNamedObject(&"lows".into())?;
        let resources = p.GetNamedObject(&"resources".into())?;
        let fps = number(&p, "rendered_fps")?;
        let frames = count(&p, "frames")?;
        let seconds = number(&p, "seconds")?;
        let coverage = number(&p, "coverage_pct")?;
        let stalls = [count(&p, "ge50")?, count(&p, "ge100")?, count(&p, "ge500")?];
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
            folder,
            console: if series_s { "Series S" } else { "Series X" },
            automatic_shutdown: r.GetNamedBoolean(&"automatic_shutdown".into())?,
            fps,
            frames,
            seconds,
            coverage,
            stalls,
            ticks: count(&r, "ticks")?,
            mean_ms: number(&p, "mean_ms")?,
            peak_ms: number(&p, "max_ms")?,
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
    const SAMPLE: &str = r#"{"version":3,"scope":"prologue_before_boat","console":"series-s",
        "comparable":true,"inputs_verified":true,"automatic_shutdown":false,"ticks":30944,
        "performance":{"rendered_fps":59.81,"frames":5981,"seconds":100,"coverage_pct":99.8,
        "mean_ms":16.72,"max_ms":191,"ge50":6,"ge100":1,"ge500":0,
        "lows":{"1%":{"fps":36.75,"frames":60}},
        "resources":{"cpu_process_pct":{"mean":12,"peak":44},"gpu_busy_pct":null}}}"#;
    #[test]
    fn report_preserves_optional_counters_and_manual_shutdown() {
        let p = Report::parse(SAMPLE, PathBuf::new(), true).unwrap();
        assert_eq!(p.console, "Series S");
        assert!(!p.automatic_shutdown);
        assert_eq!(p.lows, [Some((36.75, 60)), None, None]);
        assert_eq!(p.stalls, [6, 1, 0]);
        assert_eq!(p.resources, [Some((12., 44.)), None, None, None]);
    }
    #[test]
    fn never_score_incomplete_wrong_profile_or_invalid_runs() {
        assert!(Report::parse(SAMPLE, PathBuf::new(), false).is_err());
        for (from, to) in [
            ("true", "false"),
            ("99.8", "84"),
            ("before_boat", "boat"),
            ("59.81", "null"),
            ("5981", "0"),
            ("\"version\":3", "\"version\":2"),
        ] {
            assert!(Report::parse(&SAMPLE.replace(from, to), PathBuf::new(), true).is_err());
        }
    }
}
