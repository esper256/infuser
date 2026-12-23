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
            if command == "publish" {
                assert!(
                    usage.contains("exclusively single-player")
                        && usage.contains("omit it when the game has multiplayer"),
                    "{usage}"
                );
            }
        }
        if binary == env!("CARGO_BIN_EXE_infuser-publisher") {
            assert!(!top.contains("render-caddy"), "{top}");
        }
    }
}

#[test]
fn validate_game_handles_authoring_and_stored_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let authoring = dir.path().join("infuser.game.json");
    let stored = dir.path().join("stored.json");
    let valid_stored = r#"{"schema_version":1,"app_id":"test","title":"Test","play_modes":["solo"],"solo_runtime":"client_only"}"#;
    for binary in [
        env!("CARGO_BIN_EXE_infuser"),
        env!("CARGO_BIN_EXE_infuser-publisher"),
    ] {
        // Authoring accepts mixed inputs exactly as publish does. The
        // connection and CLI, not the file, supply the real app and schema.
        std::fs::write(
            &authoring,
            r#"{"schema_version":99,"app_id":"not an app ID","title":"Test","play_modes":["solo"],"web_dir":"missing-export","cross_origin_isolation":true,"resolution":"hd"}"#,
        )
        .unwrap();
        let result = run(
            binary,
            &["validate-game", "./infuser.game.json"],
            dir.path(),
        );
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("not checked"));

        std::fs::write(&authoring, r#"{"title":""}"#).unwrap();
        let result = run(
            binary,
            &[
                "validate-game",
                "infuser.game.json",
                "--app",
                "test",
                "--title",
                "Test",
                "--solo",
            ],
            dir.path(),
        );
        assert!(result.status.success(), "{result:?}");
        std::fs::write(
            &authoring,
            r#"{"title":"Test","play_modes":["solo","multiplayer"],"solo_runtime":"client_only","multiplayer":{"mode":"peer_hosted","transport":"webrtc","max_players":2,"join_policy":"anytime","direct_connect":"optional","relay_fallback":"required"}}"#,
        )
        .unwrap();
        let mixed = run(
            binary,
            &["validate-game", "infuser.game.json", "--solo"],
            dir.path(),
        );
        assert!(!mixed.status.success(), "{mixed:?}");
        assert!(
            String::from_utf8_lossy(&mixed.stderr).contains("declares multiplayer"),
            "{mixed:?}"
        );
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

        std::fs::write(&stored, valid_stored).unwrap();
        let result = run(binary, &["validate-game", "stored.json"], dir.path());
        assert!(result.status.success(), "{result:?}");
        let mut with_extra: serde_json::Value = serde_json::from_str(valid_stored).unwrap();
        with_extra["web_dir"] = serde_json::json!("dist");
        std::fs::write(&stored, with_extra.to_string()).unwrap();
        let result = run(binary, &["validate-game", "stored.json"], dir.path());
        assert!(!result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("unknown field `web_dir`"));
    }
}

#[test]
fn sdk_starter_checks_the_export_and_leaves_existing_projects_alone() {
    for binary in [
        env!("CARGO_BIN_EXE_infuser"),
        env!("CARGO_BIN_EXE_infuser-publisher"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let init = ["sdk", "init", "--engine", "web", "--target", "1"];
        let output = run(binary, &init, root.path());
        assert!(output.status.success(), "{output:?}");
        let check = ["sdk", "check", ".", "--offline"];
        assert!(run(binary, &check, root.path()).status.success());
        let entry = root.path().join("web/index.html");
        std::fs::write(&entry, "/_infuser/sdk.js").unwrap();
        let output = run(binary, &init, root.path());
        assert!(String::from_utf8_lossy(&output.stdout).contains("unchanged"));
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), "/_infuser/sdk.js");
        assert!(!run(binary, &check, root.path()).status.success());
        assert!(
            !run(
                binary,
                &["sdk", "check", ".", "--offline", "--credentials", "ignored"],
                root.path()
            )
            .status
            .success()
        );
    }
}

#[test]
fn sdk_check_uses_vite_output_and_respects_explicit_directories() -> std::io::Result<()> {
    let binary = env!("CARGO_BIN_EXE_infuser-publisher");
    let root = tempfile::tempdir().unwrap();
    let project = root.path();
    let check = ["sdk", "check", ".", "--offline"];
    std::fs::write(
        project.join("package.json"),
        r#"{"dependencies":{"vite":"1"}}"#,
    )?;
    std::fs::write(project.join("index.html"), "source")?;
    let config = project.join("infuser.game.json");
    let mut settings = serde_json::json!({"title":"Test", "sdk":{"target":1},
        "play_modes":["solo"],"solo_runtime":"client_only"});
    std::fs::write(&config, settings.to_string())?;
    let missing = run(binary, &check, project);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("dist"));
    std::fs::create_dir(project.join("dist"))?;
    std::fs::write(project.join("dist/index.html"), "built")?;
    std::fs::write(project.join("index.html"), "/_infuser/sdk.js")?;
    assert!(run(binary, &check, project).status.success());
    settings["web_dir"] = serde_json::json!(".");
    std::fs::write(config, settings.to_string())?;
    assert!(!run(binary, &check, project).status.success());
    assert!(
        run(
            binary,
            &["sdk", "check", ".", "--offline", "--web-dir", "dist"],
            project
        )
        .status
        .success()
    );
    Ok(())
}

#[test]
fn migration_preview_uses_the_published_guide_without_changing_the_project() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("infuser.game.json");
    let export = root.path().join("dist");
    std::fs::create_dir(&export).unwrap();
    std::fs::write(export.join("index.html"), "game").unwrap();
    std::fs::write(root.path().join("Cargo.toml"), "").unwrap();
    // Vite's source index and an unrelated Wasm file are outside the export.
    std::fs::write(
        root.path().join("package.json"),
        r#"{"devDependencies":{"vite":"1"}}"#,
    )
    .unwrap();
    std::fs::write(root.path().join("index.html"), "source").unwrap();
    std::fs::write(root.path().join("unused.wasm"), "unused").unwrap();
    for (source, wasm, expected) in [
        ("{}", false, "legacy-to-10"),
        (
            r#"{"sdk":{"major":1,"api_major":1}}"#,
            false,
            "preview-v1-to-10",
        ),
        (r#"{"web_dir":"dist"}"#, false, "legacy-to-10"),
        ("{}", true, "legacy-to-10"),
        (r#"{"web_dir":"dist"}"#, true, "legacy-to-10"),
        (
            r#"{"solo_runtime":"shared_server"}"#,
            true,
            "outside the managed WebSocket session protocol",
        ),
        (
            r#"{"multiplayer":{"mode":"dedicated"}}"#,
            true,
            "outside the managed WebSocket session protocol",
        ),
        (
            r#"{"play_modes":["solo"],"solo_runtime":"shared_server","server_start":"on_demand","sessions":{"policy":"multiple","max_players_per_session":2},"sdk":{"major":1,"api_major":1,"required_capabilities":["sessions.v1","connections.websocket.v1"]}}"#,
            true,
            "preview-v1-to-10",
        ),
        (r#"{"native_windows":"windows"}"#, true, "Keep all exports"),
        (r#"{"native_linux":"linux"}"#, true, "Keep all exports"),
    ] {
        if wasm {
            std::fs::write(export.join("app.wasm"), "wasm").unwrap();
        }
        std::fs::write(&config, source).unwrap();
        let output = run(
            env!("CARGO_BIN_EXE_infuser-publisher"),
            &["sdk", "init", "--engine", "web", "--target", "1"],
            root.path(),
        );
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(expected));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), source);
    }
}
