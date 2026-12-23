use super::*;
use std::collections::BTreeMap;

fn scratch(name: &str, test: impl FnOnce(&Path)) {
    let path = std::env::temp_dir().join(format!("larp-amz-{}-{name}", std::process::id()));
    fs::create_dir(&path).unwrap();
    test(&path);
    fs::remove_dir_all(&path).unwrap();
}

#[test]
fn all_catalogue_fields_roundtrip_and_reject_unknown_input() {
    scratch("catalogue", |dir| {
        let fields = settings::catalog();
        let label = |key| fields.iter().find(|f| f.key == key).unwrap().label.as_str();
        assert_eq!(label("resolution"), "Resolution");
        assert_eq!(label("display_monitor"), "Monitor");
        assert_eq!(label("language"), "In-game menu language");
        let mut v = settings::defaults();
        assert_eq!(v.len(), fields.len());
        assert_eq!(settings::load(dir).unwrap(), v);
        for field in &fields {
            assert!(field.choices.contains(&v[field.key]), "{}", field.key);
            assert!(!field.label.is_empty());
            v.insert(field.key.into(), field.choices.last().unwrap().clone());
        }
        settings::save(dir, &v, true).unwrap();
        assert!(settings::series_s(dir).unwrap());
        assert_eq!(settings::load(dir).unwrap(), v);
        let good = v.clone();
        for (key, value) in [
            ("upscaler_scale", "32"),
            ("card_budget", "1048577"),
            ("stream_budget", "0"),
            ("fsr_fg_version", "3.1\nLARP_PRELOAD=1"),
            ("display_monitor", "-1"),
            ("frame_rate", "900"),
            ("dlss_preset", "P"),
            ("fsr_version", "9"),
            ("LARP_GAME_DIR", "no"),
        ] {
            let mut bad = good.clone();
            bad.insert(key.into(), value.into());
            assert!(settings::save(dir, &bad, false).is_err(), "{key}");
        }
        assert_eq!(settings::load(dir).unwrap(), good);
    });
}

#[test]
fn legacy_language_migrates_in_f10_and_imported_profiles() {
    scratch("language", |dir| {
        let data = dir.join("data").join(TITLE_ID);
        fs::create_dir_all(&data).unwrap();
        let path = data.join("settings.ini");
        for token in ["fr", "FR", "2.0"] {
            fs::write(&path, format!("[picture]\nlanguage = {token} ; note\n")).unwrap();
            let values = settings::load(dir).unwrap();
            assert_eq!(values["language"], "en");
            let profile = crate::profiles::decode(&format!("language={token}\n")).unwrap();
            assert_eq!(profile["language"], "en");
            settings::save(dir, &values, false).unwrap();
            assert!(
                fs::read_to_string(&path)
                    .unwrap()
                    .contains("language = en ; note")
            );
        }
        assert_eq!(
            crate::profiles::decode("language=de").unwrap()["language"],
            "de"
        );
    });
}

#[test]
fn settings_migration_preserves_f10_comments_aliases_and_saves() {
    scratch("migration", |dir| {
        let data = dir.join("data").join(TITLE_ID);
        fs::create_dir_all(data.join("saves")).unwrap();
        fs::write(data.join("saves/player"), b"keep").unwrap();
        fs::write(
            dir.join("options.ini"),
            "frame_rate = 40\r\nstream_budget = 2050\r\n",
        )
        .unwrap();
        let picture = data.join("settings.ini");
        let original = "\u{feff}[picture]\r\nresolution = 1440p\r\nupscaler = 2\r\nframe_rate = default ; setting\r\n[untested]\r\nlod_scale = 1.5\r\nfuture = yes\r\n";
        fs::write(&picture, original).unwrap();
        let menu = data.join("menu_style.ini");
        fs::write(&menu, "\u{feff}console = series-s # test\r\nstyle = new\r\ndisplay_mode = borderless ; note\r\n").unwrap();
        assert!(settings::series_s(dir).unwrap());
        let mut v = settings::load(dir).unwrap();
        assert_eq!(v["frame_rate"], "40");
        assert_eq!(v["stream_budget"], "2050");
        assert_eq!(v["upscaler"], "fsr");
        assert_eq!(v["resolution"], "2560x1440");
        assert_eq!(v["display_mode"], "borderless");
        assert_eq!(v["object_detail_distance"], "1.5");
        v.insert("frame_rate".into(), "120".into());
        settings::save(dir, &v, false).unwrap();
        assert!(!settings::series_s(dir).unwrap());
        let updated = fs::read_to_string(&menu).unwrap();
        assert!(updated.starts_with("\u{feff}# test\r\nconsole = series-x\r\nstyle = new\r\n; note\r\ndisplay_mode = borderless\r\n"));
        assert_eq!(
            fs::read_to_string(&picture).unwrap(),
            original.replace("default", "120")
        );
        assert!(
            fs::read_to_string(dir.join("options.ini"))
                .unwrap()
                .contains("frame_rate = 40")
        );
        // Simulate resetting F10. A stale .cmd override must not reappear.
        fs::write(&picture, original).unwrap();
        fs::write(&menu, "style = new\n").unwrap();
        let after = settings::load(dir).unwrap();
        assert_eq!(after["frame_rate"], "default");
        assert_eq!(after["stream_budget"], "default");
        assert_eq!(after["ds_triggers"], "auto");
        assert_eq!(fs::read(data.join("saves/player")).unwrap(), b"keep");
    });
}

#[test]
fn settings_handles_both_utf16_encodings_and_rejects_truncation() {
    scratch("unicode", |dir| {
        let ini = dir.join("options.ini");
        for le in [false, true] {
            let encode = |s: &str| {
                s.encode_utf16()
                    .flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() })
                    .collect::<Vec<_>>()
            };
            let orig = "\u{feff}; Monitor №\r\ndisplay_monitor = 1\r\nstream_budget = default\r\nframe_rate = 60\r\n";
            fs::write(&ini, encode(orig)).unwrap();
            let mut values = settings::load(dir).unwrap();
            values.insert("display_monitor".into(), "3".into());
            settings::save(dir, &values, false).unwrap();
            assert_eq!(
                fs::read(&ini).unwrap(),
                encode(&orig.replace(" = 1", " = 3"))
            );
        }
        fs::write(&ini, [0xff, 0xfe, 0]).unwrap();
        assert!(settings::save(dir, &settings::defaults(), false).is_err());
        assert_eq!(fs::read(&ini).unwrap(), [0xff, 0xfe, 0]);
    });
}

#[test]
fn series_commands_preserve_paths_budgets_and_bootstrap_isolation() {
    scratch("argv", |dir| {
        let game = dir.join("Games & media №1");
        fs::create_dir_all(game.join("data/ttdb/graphics")).unwrap();
        fs::create_dir_all(dir.join("bin/shader-replace")).unwrap();
        for file in ["bin/larp.exe", "bin/shader-replace/test.dxil"] {
            fs::write(dir.join(file), b"test").unwrap();
        }
        for file in [
            TITLE,
            "appdata0.rpf",
            "levels.rpf",
            "common.rpf",
            "data/ttdb/graphics/ttdb_graphics.ttpf",
        ] {
            fs::write(game.join(file), b"test").unwrap();
        }
        assert!(check(dir, &game).is_err());
        fs::write(
            game.join("MicrosoftGame.config"),
            "<Game><TitleId>7952987A</TitleId></Game>",
        )
        .unwrap();
        let mut values = settings::defaults();
        for (key, value) in [
            ("stream_budget", "2000"),
            ("card_budget", "7168"),
            ("display_monitor", "2"),
            ("upscaler_scale", "78"),
            ("dlss_preset", "L"),
            ("fsr_version", "2.3"),
            ("fsr_fg_version", "3.1"),
            ("mip_precreate", "off"),
            ("fg_hudless", "off"),
        ] {
            values.insert(key.into(), value.into());
        }
        for series_s in [true, false] {
            settings::save(dir, &values, series_s).unwrap();
            assert_eq!(settings::series_s(dir).unwrap(), series_s);
            let play = run(dir, &game, series_s, &values, false).unwrap();
            let boot = run(dir, &game, series_s, &values, true).unwrap();
            let prep = precompile(dir, &game, series_s, &values).unwrap();
            let argv = |cmd: &Command| {
                cmd.get_args()
                    .map(|s| s.to_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            };
            let args = argv(&play);
            let console = if series_s { "series-s" } else { "series-x" };
            assert_eq!(args[1], game.join(TITLE).to_str().unwrap());
            assert_eq!(
                args[2..],
                [
                    "--execute",
                    "--console",
                    console,
                    "--card-budget",
                    "7168",
                    "--",
                    "-skipToIIS"
                ]
            );
            assert_eq!(argv(&boot)[7], "--prep-progress");
            assert_eq!(
                argv(&prep)[2..],
                ["--console", console, "--card-budget", "7168"]
            );
            let env = |cmd: &Command| {
                cmd.get_envs()
                    .filter_map(|(k, v)| Some((k.to_str()?.to_owned(), v?.to_str()?.to_owned())))
                    .collect::<BTreeMap<_, _>>()
            };
            let vars = env(&play);
            let mut offline = env(&prep);
            assert_eq!(offline.remove("LARP_LANGUAGE").as_deref(), Some("en"));
            assert_eq!(vars, offline);
            let mut warm = env(&boot);
            assert_eq!(warm.remove("LARP_PRELOAD").as_deref(), Some("1"));
            assert_eq!(vars, warm);
            assert!(!vars.contains_key("LARP_D3D12_DRED"));
            assert!(!vars.contains_key("LARP_FRAME_RATE"));
            assert_eq!(vars["LARP_UPSCALER_SCALE"], "0.78");
            assert_eq!(vars["LARP_DLSS_PRESET"], "L");
            assert_eq!(vars["LARP_FSR_VERSION"], "2.3");
            assert_eq!(vars["LARP_FSR_FG_VERSION"], "3.1");
            assert_eq!(vars["LARP_FG_HUDLESS"], "0");
            assert_eq!(vars["LARP_MIPS_PRECREATE"], "0");
            assert_eq!(vars["LARP_DISPLAY_MONITOR"], "2");
            assert_eq!(vars["LARP_GPU_STAGE_TIMES"], "1");
            let mut reduced = values.clone();
            reduced.insert("gpu_timings".into(), "pacing".into());
            let light = run(dir, &game, series_s, &reduced, false).unwrap();
            assert_eq!(argv(&light), args);
            let mut expected = vars;
            expected.insert("LARP_GPU_STAGE_TIMES".into(), "pacing".into());
            for key in ["LARP_GPU_PASS_TIMES", "LARP_GPU_LIGHTING_TIMES", "LARP_LOG_PSO"] {
                assert!(expected.remove(key).is_some());
            }
            assert_eq!(env(&light), expected);
            reduced.insert("gpu_timings".into(), "off".into());
            expected.remove("LARP_GPU_STAGE_TIMES");
            expected.remove("LARP_GPU_REPORT_PATH");
            assert_eq!(env(&run(dir, &game, series_s, &reduced, false).unwrap()), expected);
        }
    });
}
