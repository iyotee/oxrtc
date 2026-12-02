//! `oxrtc service ...` as a program, with no administrator rights: what is
//! refused before the service manager is asked for anything, and what the
//! manager's refusals are said as. Installing, starting and removing a real
//! service needs an elevated prompt: `service_lifecycle` below does it and is
//! ignored (`cargo test -p oxrtc --test service -- --ignored`, from an
//! administrator's prompt), as the owner's PC proof of D64 runs it.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::process::{Command, Output};

fn oxrtc(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_oxrtc")).args(args).output().unwrap()
}

fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

#[test]
fn a_service_command_with_no_verb_or_an_unknown_one_is_a_usage_error() {
    for args in [&["service"][..], &["service", "restart"], &["service", "install"], &["service", "stop", "-force"]] {
        let output = oxrtc(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {}", text(&output));
        assert!(text(&output).contains("usage of oxrtc"), "{args:?}: {}", text(&output));
    }
}

#[cfg(not(windows))]
#[test]
fn off_windows_a_service_says_where_the_unit_is() {
    let output = oxrtc(&["service", "start"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output).contains("packaging/systemd/oxrtc.service"), "{}", text(&output));
}

#[cfg(windows)]
mod windows {
    use std::path::Path;

    use super::*;

    #[test]
    fn install_refuses_a_missing_or_broken_configuration_before_touching_the_manager() {
        let missing =
            oxrtc(&["service", "install", "-config", "no-such-oxrtc-file.yaml", "-name", "oxrtc-test-missing"]);
        assert_eq!(missing.status.code(), Some(1), "{}", text(&missing));
        assert!(text(&missing).contains("cannot read"), "{}", text(&missing));
        assert!(text(&missing).contains("no-such-oxrtc-file.yaml"), "{}", text(&missing));

        let directory = std::env::temp_dir().join(format!("oxrtc-service-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let broken = directory.join("broken.yaml");
        std::fs::write(&broken, "api: [this is not a mapping\n").unwrap();
        let output = oxrtc(&["service", "install", "-config", broken.to_str().unwrap(), "-name", "oxrtc-test-broken"]);
        assert_eq!(output.status.code(), Some(1), "{}", text(&output));
        assert!(text(&output).contains("broken.yaml"), "{}", text(&output));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_service_that_is_not_installed_is_said_not_to_exist() {
        for verb in ["start", "stop", "uninstall"] {
            let output = oxrtc(&["service", verb, "-name", "oxrtc-test-never-installed"]);
            assert_eq!(output.status.code(), Some(1), "{verb}: {}", text(&output));
            assert!(text(&output).contains("no such service"), "{verb}: {}", text(&output));
        }
    }

    #[test]
    fn run_from_a_console_says_it_is_the_service_managers() {
        let output = oxrtc(&["service", "run", "-config", "x.yaml", "-name", "oxrtc-test-console"]);
        assert_eq!(output.status.code(), Some(1), "{}", text(&output));
        assert!(text(&output).contains("service manager starts"), "{}", text(&output));
    }

    /// Installed, started, answering, stopped, removed. Needs an administrator.
    #[test]
    #[ignore = "installs a real Windows service: run elevated"]
    fn service_lifecycle() {
        let name = "oxrtc-lifecycle-test";
        let directory = std::env::temp_dir().join(format!("oxrtc-service-lifecycle-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = listener.local_addr().unwrap();
        drop(listener);
        let config = directory.join("oxrtc.yaml");
        std::fs::write(
            &config,
            format!(
                "api:\n  listen: \"{api}\"\n  username: \"u\"\n  password: \"p\"\nrtsp:\n  listen: \"127.0.0.1:0\"\nwebrtc:\n  listen: \"127.0.0.1:0\"\n"
            ),
        )
        .unwrap();
        let ok = |args: &[&str]| {
            let output = oxrtc(args);
            assert!(output.status.success(), "{args:?}: {}", text(&output));
        };
        ok(&["service", "install", "-config", config.to_str().unwrap(), "-name", name, "-account", "localsystem"]);
        ok(&["service", "start", "-name", name]);
        let stream = std::net::TcpStream::connect(api).unwrap();
        drop(stream);
        assert!(Path::new(&directory.join("oxrtc.log")).exists());
        ok(&["service", "stop", "-name", name]);
        ok(&["service", "uninstall", "-name", name]);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
