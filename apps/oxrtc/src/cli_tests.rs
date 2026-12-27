use super::*;

fn run(args: &[&str]) -> Result<Command, CliError> {
    parse(args.iter().map(|a| (*a).to_owned()))
}

fn file(path: &str) -> Layer {
    Layer::File(PathBuf::from(path))
}

fn only(layers: Vec<Layer>) -> Result<Command, CliError> {
    Ok(Command::Run { layers, daemon: false, strict: false })
}

#[test]
fn every_spelling_of_the_config_flag() {
    for args in [
        &["-config", "a.yaml"][..],
        &["--config", "a.yaml"],
        &["-config=a.yaml"],
        &["--config=a.yaml"],
        &["-c", "a.yaml"],
        &["--c", "a.yaml"],
        &["-c=a.yaml"],
        &["--c=a.yaml"],
    ] {
        assert_eq!(run(args), only(vec![file("a.yaml")]), "{args:?}");
    }
    assert_eq!(run(&["-config", "C:/with space/go2rtc.yaml"]), only(vec![file("C:/with space/go2rtc.yaml")]));
}

#[test]
fn config_is_given_any_number_of_times_in_order() {
    assert_eq!(
        run(&["-c", "a.yaml", "-c", "{log: {level: debug}}", "--config", "log.level=trace"]),
        only(vec![
            file("a.yaml"),
            Layer::Inline("{log: {level: debug}}".into()),
            Layer::Set { path: vec!["log".into(), "level".into()], value: "trace".into() },
        ])
    );
}

#[test]
fn the_number_of_config_arguments_is_bounded() {
    let mut args: Vec<&str> = Vec::new();
    for _ in 0..MAX_LAYERS {
        args.extend(["-c", "a.yaml"]);
    }
    assert!(matches!(run(&args), Ok(Command::Run { .. })));
    args.extend(["-c", "a.yaml"]);
    assert_eq!(run(&args), Err(CliError::TooMany));
}

#[test]
fn version_wins_whatever_comes_after() {
    for flag in ["--version", "-version", "-v", "--v"] {
        assert_eq!(run(&[flag]), Ok(Command::Version), "{flag}");
        assert_eq!(run(&[flag, "junk"]), Ok(Command::Version), "{flag}");
    }
    assert_eq!(run(&["-c", "a.yaml", "-v"]), Ok(Command::Version));
}

#[test]
fn help_is_asked_with_h_or_help() {
    for flag in ["-h", "--help", "-help"] {
        assert_eq!(run(&[flag]), Ok(Command::Help), "{flag}");
    }
}

#[test]
fn the_daemon_flag_is_d_or_daemon() {
    for flag in ["-d", "--daemon", "-daemon"] {
        assert_eq!(
            run(&[flag, "-c", "a.yaml"]),
            Ok(Command::Run { layers: vec![file("a.yaml")], daemon: true, strict: false }),
            "{flag}"
        );
    }
    assert_eq!(run(&["-d"]), Ok(Command::Run { layers: vec![], daemon: true, strict: false }));
}

#[test]
fn no_flag_is_a_run_that_looks_for_its_default_file() {
    assert_eq!(run(&[]), only(vec![]));
}

#[test]
fn validate_conf_takes_its_sources_after_it_in_every_spelling() {
    let validate = |layers: Vec<Layer>, strict| Ok(Command::Validate { layers, strict });
    for args in [
        &["--check", "a.yaml"][..],
        &["-check", "a.yaml"],
        &["--check=a.yaml"],
        &["--validate-conf", "a.yaml"],
        &["--validate-conf=a.yaml"],
        &["--validate-conf", "-c", "a.yaml"],
        &["-c", "a.yaml", "--validate-conf"],
    ] {
        assert_eq!(run(args), validate(vec![file("a.yaml")], false), "{args:?}");
    }
    // None given: the default sources.
    assert_eq!(run(&["--validate-conf"]), validate(vec![], false));
    // Several, in order, a key=value among them, and --strict anywhere.
    assert_eq!(
        run(&["--validate-conf", "a.yaml", "log.level=debug", "--strict", "{api: {}}"]),
        validate(
            vec![file("a.yaml"), Layer::of_argument("log.level=debug").unwrap(), Layer::Inline("{api: {}}".into())],
            true
        )
    );
    assert_eq!(run(&["--check="]), Err(CliError::MissingValue("--check=".into())));
    assert_eq!(run(&["--check", "a", "--check", "b"]), Err(CliError::OneMode));
    assert_eq!(run(&["--check", "a", "--print-config"]), Err(CliError::OneMode));
    assert_eq!(run(&["a.yaml"]), Err(CliError::Unknown("a.yaml".into())));
}

#[test]
fn print_config_and_strict() {
    assert_eq!(run(&["--print-config"]), Ok(Command::Print { layers: vec![], strict: false }));
    assert_eq!(
        run(&["--print-config", "a.yaml", "-c", "b.yaml", "--strict"]),
        Ok(Command::Print { layers: vec![file("a.yaml"), file("b.yaml")], strict: true })
    );
    assert_eq!(
        run(&["--strict", "-c", "a.yaml"]),
        Ok(Command::Run { layers: vec![file("a.yaml")], daemon: false, strict: true })
    );
    assert_eq!(run(&["--strict=1"]), Err(CliError::Unknown("--strict=1".into())));
}

#[test]
fn the_version_line_reads_like_go2rtcs() {
    let line = version_line("0.1.0");
    let words: Vec<&str> = line.split(' ').collect();
    assert_eq!(words.get(..3), Some(&["oxrtc", "version", "0.1.0"][..]), "{line}");
    let platform = words.get(3).copied().unwrap_or_default();
    assert!(
        ["windows/amd64", "linux/amd64", "linux/arm64"].contains(&platform)
            || cfg!(not(any(windows, target_os = "linux"))),
        "{line}"
    );
    assert_eq!(words.len(), 4, "{line}");
}

#[test]
fn usage_errors() {
    assert_eq!(run(&["-config"]), Err(CliError::MissingValue("-config".into())));
    assert_eq!(run(&["-c"]), Err(CliError::MissingValue("-c".into())));
    assert_eq!(run(&["--config="]), Err(CliError::MissingValue("--config=".into())));
    assert_eq!(run(&["a.yaml"]), Err(CliError::Unknown("a.yaml".into())));
    assert_eq!(run(&["-bogus"]), Err(CliError::Unknown("-bogus".into())));
    assert_eq!(run(&["---config", "a"]), Err(CliError::Unknown("---config".into())));
    assert_eq!(run(&["-version=1"]), Err(CliError::Unknown("-version=1".into())));
    assert_eq!(run(&["-d=1"]), Err(CliError::Unknown("-d=1".into())));
    assert_eq!(run(&["-c", "log..level=1"]), Err(CliError::BadSet));
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("oxrtc-cli-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_run_with_no_c_finds_oxrtc_yaml_then_go2rtc_yaml() {
    let dir = scratch("default");
    let find = |dir: &Path| default_layers(None, dir, None, &[]);
    assert!(matches!(find(&dir), Err(CliError::NothingFound(_))));
    // A directory of that name is not a file.
    std::fs::create_dir(dir.join("oxrtc.yaml")).unwrap();
    assert!(matches!(find(&dir), Err(CliError::NothingFound(_))));
    std::fs::write(dir.join("go2rtc.yaml"), "x: 1\n").unwrap();
    assert_eq!(find(&dir), Ok(vec![Layer::File(dir.join("go2rtc.yaml"))]));
    std::fs::remove_dir(dir.join("oxrtc.yaml")).unwrap();
    std::fs::write(dir.join("oxrtc.yaml"), "x: 1\n").unwrap();
    assert_eq!(find(&dir), Ok(vec![Layer::File(dir.join("oxrtc.yaml"))]), "oxrtc.yaml first");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_search_is_the_working_directory_then_beside_the_program_then_the_system_then_go2rtc() {
    let work = scratch("work");
    let exe = scratch("exe");
    let sys = scratch("sys");
    let system = [sys.join("a/oxrtc.yaml"), sys.join("b/oxrtc.yaml")];
    std::fs::create_dir_all(sys.join("b")).unwrap();
    let find = || default_layers(None, &work, Some(&exe), &system);
    // The order is written down, and the error lists every place.
    let Err(CliError::NothingFound(places)) = find() else { panic!("a search of empty places found something") };
    let expected = [
        work.join("oxrtc.yaml"),
        exe.join("oxrtc.yaml"),
        system[0].clone(),
        system[1].clone(),
        work.join("go2rtc.yaml"),
    ];
    let expected: Vec<String> = expected.iter().map(|p| p.display().to_string()).collect();
    assert_eq!(places, expected.join(", "));
    std::fs::write(work.join("go2rtc.yaml"), "x: 1\n").unwrap();
    assert_eq!(find(), Ok(vec![Layer::File(work.join("go2rtc.yaml"))]));
    std::fs::write(&system[1], "x: 1\n").unwrap();
    assert_eq!(find(), Ok(vec![Layer::File(system[1].clone())]), "the system's before go2rtc.yaml");
    std::fs::write(exe.join("oxrtc.yaml"), "x: 1\n").unwrap();
    assert_eq!(find(), Ok(vec![Layer::File(exe.join("oxrtc.yaml"))]), "beside the program before the system's");
    std::fs::write(work.join("oxrtc.yaml"), "x: 1\n").unwrap();
    assert_eq!(find(), Ok(vec![Layer::File(work.join("oxrtc.yaml"))]), "the working directory first");
    for dir in [work, exe, sys] {
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn oxrtc_config_is_split_as_path_is_and_wins_over_the_places() {
    let dir = scratch("env");
    std::fs::write(dir.join("oxrtc.yaml"), "x: 1\n").unwrap();
    let joined = std::env::join_paths([Path::new("/one/a.yaml"), Path::new(""), Path::new("/two/b.yaml")]).unwrap();
    assert_eq!(
        default_layers(Some(&joined), &dir, None, &[]),
        Ok(vec![Layer::File("/one/a.yaml".into()), Layer::File("/two/b.yaml".into())]),
        "an empty entry is skipped, a file that may not exist is kept: the load warns of it"
    );
    // An empty value is as if unset.
    assert_eq!(default_layers(Some(OsStr::new("")), &dir, None, &[]), Ok(vec![Layer::File(dir.join("oxrtc.yaml"))]));
    let many: Vec<PathBuf> = (0..=MAX_LAYERS).map(|i| PathBuf::from(format!("/c/{i}.yaml"))).collect();
    let many = std::env::join_paths(many).unwrap();
    assert_eq!(default_layers(Some(&many), &dir, None, &[]), Err(CliError::TooManyInEnv));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_schema_is_asked_with_schema_and_takes_no_value() {
    for flag in ["--schema", "-schema"] {
        assert_eq!(run(&[flag]), Ok(Command::Schema), "{flag}");
    }
    assert_eq!(run(&["--schema=x"]), Err(CliError::Unknown("--schema=x".into())));
}

#[test]
fn the_help_does_not_say_that_daemon_mode_is_missing_on_windows() {
    // D112: `-d` runs on Windows too; the help text said otherwise.
    let line = USAGE.lines().find(|line| line.contains("--daemon")).unwrap_or_default();
    assert!(!line.contains("not on Windows"), "{line}");
}
