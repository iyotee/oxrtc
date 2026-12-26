use std::io::Cursor;

use super::*;

fn parsed(args: &[&str]) -> Result<AuthCommand, CliError> {
    crate::cli_auth::parse(std::iter::once("check").chain(args.iter().copied()).map(str::to_owned))
}

fn check(args: &[&str]) -> CheckArgs {
    match parsed(args) {
        Ok(AuthCommand::Check(args)) => args,
        other => panic!("{args:?} is not a check: {other:?}"),
    }
}

/// A configuration file that lives for the test.
struct Config(PathBuf);

impl Config {
    fn new(name: &str, text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("oxrtc-auth-check-{}-{name}.yaml", std::process::id()));
        std::fs::write(&path, text).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

const FILE: &str = "api: {username: admin, password: adminpw}\nauth:\n  users:\n    - {user: alice, pass: alicepw, roles: [viewer], ips: [192.168.1.0/24]}\n    - {user: any, permissions: [{action: read, path: \"~^public\"}]}\n  roles:\n    viewer: [{action: playback}, {action: read, path: \"cam*\", except: [cam9]}]\n";

fn run_with(file: &Config, args: &[&str], stdin: &str) -> Result<(bool, String), AuthError> {
    let mut all = vec!["-c", file.path()];
    all.extend_from_slice(args);
    run(&check(&all), &mut Cursor::new(stdin.as_bytes().to_vec()))
}

#[test]
fn the_flags_are_read() {
    let args = check(&[
        "-c",
        "oxrtc.yaml",
        "--user",
        "alice",
        "--password-stdin",
        "--action",
        "read",
        "--path",
        "cam1",
        "--ip",
        "192.168.1.5",
        "--protocol",
        "rtsp",
    ]);
    assert_eq!(args.config, PathBuf::from("oxrtc.yaml"));
    assert_eq!(
        (args.user.as_deref(), args.password_stdin, args.action, args.path.as_str()),
        (Some("alice"), true, Action::Read, "cam1")
    );
    assert_eq!((args.ip, args.protocol), ("192.168.1.5".parse().unwrap(), Protocol::Rtsp));
}

#[test]
fn what_is_missing_or_wrong_is_named_and_a_word_is_never_quoted() {
    assert_eq!(parsed(&["--action", "read"]), Err(CliError::AuthCheckNeeds("-c FILE")));
    assert_eq!(
        parsed(&["-c", "f", "--action", "read", "--ip", "1.2.3.4"]),
        Err(CliError::AuthCheckNeeds("--protocol"))
    );
    assert_eq!(parsed(&["-c", "f", "--action", "write"]), Err(CliError::BadChoice("--action".into())));
    assert_eq!(parsed(&["-c", "f", "--ip", "nope"]), Err(CliError::BadChoice("--ip".into())));
    assert_eq!(parsed(&["-c", "f", "hunter2"]), Err(CliError::AuthNoWord));
    assert_eq!(parsed(&["-c", "f", "--password=hunter2"]), Err(CliError::Unknown("--password".into())));
    assert_eq!(parsed(&["-c", "f", "-c", "g"]), Err(CliError::FlagTwice("-c".into())));
}

#[test]
fn a_viewer_from_its_network_is_let_in_by_the_rule_that_names_it() {
    let file = Config::new("allow", FILE);
    let base = ["--user", "alice", "--password-stdin", "--protocol", "rtsp", "--ip", "192.168.1.5"];
    let ask = |action: &str, path: &str, stdin: &str| {
        let mut args = base.to_vec();
        args.extend(["--action", action, "--path", path]);
        run_with(&file, &args, stdin).unwrap()
    };
    assert_eq!(
        ask("read", "cam1", "alicepw\n"),
        (true, "allow: user alice permission 1 (counting roles first, from 0)".into())
    );
    assert!(ask("playback", "x", "alicepw\n").0);
    assert!(!ask("read", "cam9", "alicepw\n").0, "except");
    assert!(!ask("read", "cam1", "wrong\n").0);
    assert!(!ask("publish", "cam1", "alicepw\n").0);
}

#[test]
fn the_address_and_the_anonymous_user_are_part_of_the_answer() {
    let file = Config::new("addr", FILE);
    let outside = [
        "--user",
        "alice",
        "--password-stdin",
        "--protocol",
        "rtsp",
        "--ip",
        "10.0.0.5",
        "--action",
        "read",
        "--path",
        "cam1",
    ];
    assert!(!run_with(&file, &outside, "alicepw\n").unwrap().0);
    let anonymous = ["--protocol", "hls", "--ip", "203.0.113.9", "--action", "read", "--path", "public-lobby"];
    assert!(run_with(&file, &anonymous, "").unwrap().0);
    let asked = ["--protocol", "rtsp", "--ip", "203.0.113.9", "--action", "read", "--path", "cam1"];
    let (allowed, line) = run_with(&file, &asked, "").unwrap();
    assert!(!allowed && line.contains("no user fits"), "{line}");
    let api = ["--user", "admin", "--password-stdin", "--protocol", "http", "--ip", "203.0.113.9", "--action", "api"];
    assert!(run_with(&file, &api, "adminpw\n").unwrap().0);
}

#[test]
fn a_user_with_no_password_given_is_asked_for_one_and_the_output_never_holds_a_secret() {
    let file = Config::new("ask", FILE);
    let args = ["--protocol", "rtsp", "--ip", "192.168.1.5", "--action", "read", "--path", "cam1"];
    let (allowed, line) = run_with(&file, &args, "").unwrap();
    assert!(!allowed && line.contains("asks for it"), "{line}");
    let wrong = [
        "--user",
        "alice",
        "--password-stdin",
        "--protocol",
        "rtsp",
        "--ip",
        "192.168.1.5",
        "--action",
        "read",
        "--path",
        "cam1",
    ];
    let (_, line) = run_with(&file, &wrong, "supersecretguess\n").unwrap();
    assert!(!line.contains("supersecretguess") && !line.contains("alicepw"), "{line}");
}

#[test]
fn a_file_the_server_would_refuse_is_refused_with_its_key_and_no_value() {
    let file = Config::new(
        "bad",
        "api: {username: admin, password: leakedpassword1}\nauth:\n  users:\n    - {user: bob, pass: leakedpassword2, permissions: [{action: read, path: \"~(\"}]}\n",
    );
    let args = ["--protocol", "rtsp", "--ip", "1.2.3.4", "--action", "read"];
    let message = run_with(&file, &args, "").unwrap_err().to_string();
    assert!(
        message.starts_with("auth.users[0]: permissions: entry 0: path:") && !message.contains("leakedpassword"),
        "{message}"
    );
    let missing = run(
        &check(&["-c", "no-such-file.yaml", "--protocol", "rtsp", "--ip", "1.2.3.4", "--action", "read"]),
        &mut Cursor::new(Vec::new()),
    );
    assert_eq!(missing.unwrap_err().to_string(), "the configuration file cannot be read");
    let no_pw = ["--user", "alice", "--protocol", "rtsp", "--ip", "1.2.3.4", "--action", "read"];
    assert_eq!(
        run_with(&Config::new("nopw", FILE), &no_pw, "").unwrap_err().to_string(),
        "--user needs --password-stdin"
    );
    let empty = ["--user", "alice", "--password-stdin", "--protocol", "rtsp", "--ip", "1.2.3.4", "--action", "read"];
    assert!(matches!(run_with(&Config::new("empty", FILE), &empty, "\n"), Err(AuthError::NoPassword)));
}
