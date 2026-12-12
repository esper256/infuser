use std::{path::Path, process::Command};

fn run(binary: &str, args: &[&str], dir: &Path) -> std::process::Output {
    Command::new(binary)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn publishing_help_needs_no_credentials_or_project() {
    let dir = tempfile::tempdir().unwrap();
    for binary in [
        env!("CARGO_BIN_EXE_infuser"),
        env!("CARGO_BIN_EXE_infuser-publisher"),
    ] {
        let top = run(binary, &["--help"], dir.path());
        assert!(top.status.success());
        let top = String::from_utf8_lossy(&top.stdout);
        for (command, flag) in [
            ("connect", "--app"),
            ("publish", "--beta"),
            ("unpublish", "--ca-cert"),
            ("validate-game", "--solo"),
        ] {
            assert!(top.contains(command), "{top}");
            let help = run(binary, &[command, "--help"], dir.path());
            assert!(help.status.success(), "{help:?}");
            let usage = String::from_utf8_lossy(&help.stdout);
            assert!(usage.contains(command) && usage.contains(flag), "{usage}");
        }
        if binary == env!("CARGO_BIN_EXE_infuser-publisher") {
            assert!(!top.contains("render-caddy"), "{top}");
        }
    }
}

#[test]
fn validate_game_handles_authoring_and_stored_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let binary = env!("CARGO_BIN_EXE_infuser");
    let authoring = dir.path().join("infuser.game.json");
    let stored = dir.path().join("stored.json");
    std::fs::write(
        &authoring,
        r#"{"title":"Test","play_modes":["solo"],"web_dir":"missing-export","cross_origin_isolation":true,"resolution":"hd"}"#,
    )
    .unwrap();
    let result = run(binary, &["validate-game", "infuser.game.json"], dir.path());
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("not checked"));
    std::fs::write(
        &authoring,
        r#"{"play_modes":["solo"],"resolution":"invalid"}"#,
    )
    .unwrap();
    assert!(
        !run(binary, &["validate-game", "infuser.game.json"], dir.path())
            .status
            .success()
    );
    std::fs::write(
        &stored,
        r#"{"schema_version":1,"app_id":"test","title":"Test","play_modes":["solo"],"solo_runtime":"client_only"}"#,
    )
    .unwrap();
    let result = run(binary, &["validate-game", "stored.json"], dir.path());
    assert!(result.status.success(), "{result:?}");
}
