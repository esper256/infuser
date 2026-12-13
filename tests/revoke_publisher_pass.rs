//! Operators revoke the exact publisher pass they just issued.
use anyhow::{Result, ensure};
use infuser::platform;
use std::{path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_infuser"))
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn issue(config: &Path, app: &str, output: &Path) -> serde_json::Value {
    let result = run(&[
        "publisher-pass",
        config.to_str().unwrap(),
        app,
        output.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "issue {app}: {}",
        text(&result.stderr)
    );
    serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap()
}

#[test]
fn revoke_removes_only_the_exact_publisher_pass() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let config = dir.path().join("infuser.toml");
    let state = dir.path().join("state");
    std::fs::write(
        &config,
        format!("[controller]\nstate_dir={:?}", state.display().to_string()),
    )?;
    let pond_file = dir.path().join("pond.credentials.json");
    let creek_file = dir.path().join("creek.credentials.json");
    let pond = issue(&config, "pond", &pond_file);
    let creek = issue(&config, "creek", &creek_file);
    let art_file = dir.path().join("art.credentials.json");
    let art = run(&[
        "metadata-pass",
        config.to_str().unwrap(),
        art_file.to_str().unwrap(),
    ]);
    ensure!(art.status.success(), "{}", text(&art.stderr));
    let art: serde_json::Value = serde_json::from_slice(&std::fs::read(&art_file)?)?;

    let pond_id = pond["id"].as_str().unwrap();
    let creek_id = creek["id"].as_str().unwrap();
    let art_id = art["id"].as_str().unwrap();
    let pond_token = pond["token"].as_str().unwrap();
    let creek_token = creek["token"].as_str().unwrap();
    let art_token = art["token"].as_str().unwrap();
    assert_ne!(pond_id, creek_id);

    // A long-lived server handle must notice the CLI write without a restart.
    let server = platform::Database::open(&state)?;
    let before = server.catalog()?;
    assert!(before.credentials.contains_key(pond_id));
    assert!(before.credentials.contains_key(creek_id));
    assert!(before.credentials.contains_key(art_id));
    let creek_hash = before.credentials[creek_id].hash.clone();
    let art_hash = before.credentials[art_id].hash.clone();
    assert_eq!(before.credentials[art_id].role, "metadata-group");

    let prefix = &pond_id[..pond_id.len() - 1];
    let fuzzy = run(&["revoke-publisher-pass", config.to_str().unwrap(), prefix]);
    assert!(!fuzzy.status.success());
    assert!(server.catalog()?.credentials.contains_key(pond_id));
    assert!(!text(&fuzzy.stdout).contains(pond_token));
    assert!(!text(&fuzzy.stderr).contains(pond_token));

    let wrong_kind = run(&["revoke-publisher-pass", config.to_str().unwrap(), art_id]);
    assert!(!wrong_kind.status.success());
    let wrong_err = text(&wrong_kind.stderr);
    assert!(wrong_err.contains("not a publisher pass"), "{wrong_err}");
    assert!(!wrong_err.contains(art_token));
    assert!(!text(&wrong_kind.stdout).contains(art_token));
    assert_eq!(server.catalog()?.credentials[art_id].hash, art_hash);

    let unknown = run(&[
        "revoke-publisher-pass",
        config.to_str().unwrap(),
        "not-a-real-pass",
    ]);
    assert!(!unknown.status.success());
    assert_ne!(unknown.status.code(), Some(0));
    let unknown_err = text(&unknown.stderr);
    assert!(
        unknown_err.contains("was not found") && !unknown_err.contains("not-a-real-pass"),
        "{unknown_err}"
    );
    assert!(!unknown_err.contains(pond_token));
    assert!(!unknown_err.contains(creek_token));
    // A user can paste the token field instead of the id field. Do not echo it.
    let mistaken_token = run(&[
        "revoke-publisher-pass",
        config.to_str().unwrap(),
        pond_token,
    ]);
    assert!(!mistaken_token.status.success());
    assert!(!text(&mistaken_token.stdout).contains(pond_token));
    assert!(!text(&mistaken_token.stderr).contains(pond_token));
    assert_eq!(server.catalog()?.credentials.len(), 3);

    let revoked = run(&["revoke-publisher-pass", config.to_str().unwrap(), pond_id]);
    assert!(revoked.status.success(), "{}", text(&revoked.stderr));
    let stdout = text(&revoked.stdout);
    let stderr = text(&revoked.stderr);
    assert_eq!(
        stdout.trim(),
        format!("Revoked publisher pass {pond_id} (operator-issued game pass) for pond.")
    );
    for secret in [
        pond_token,
        creek_token,
        art_token,
        creek_hash.as_str(),
        art_hash.as_str(),
    ] {
        assert!(!stdout.contains(secret), "{stdout}");
        assert!(!stderr.contains(secret), "{stderr}");
    }
    assert!(!stdout.contains(creek_id));
    assert!(!stdout.contains("hash"));

    let after = server.catalog()?;
    assert!(!after.credentials.contains_key(pond_id));
    assert_eq!(after.credentials[creek_id].hash, creek_hash);
    assert_eq!(after.credentials[creek_id].app, "creek");
    assert_eq!(after.credentials[art_id].hash, art_hash);
    assert_eq!(after.credentials.len(), 2);

    let again = run(&["revoke-publisher-pass", config.to_str().unwrap(), pond_id]);
    assert!(!again.status.success());
    assert!(text(&again.stderr).contains("was not found"));
    assert_eq!(server.catalog()?.credentials.len(), 2);

    let extra = run(&[
        "revoke-publisher-pass",
        config.to_str().unwrap(),
        creek_id,
        "--force",
    ]);
    assert!(!extra.status.success());
    assert!(server.catalog()?.credentials.contains_key(creek_id));

    assert!(!run(&["revoke-publisher-pass"]).status.success());
    for flag in ["--help", "-h"] {
        let help = run(&["revoke-publisher-pass", flag]);
        assert!(help.status.success(), "{flag}: {}", text(&help.stderr));
        let usage = text(&help.stdout);
        assert!(usage.contains("revoke-publisher-pass"), "{usage}");
        assert!(usage.contains("PASS_ID"), "{usage}");
        assert!(!usage.contains(pond_token));
    }
    let top = run(&["--help"]);
    assert!(top.status.success());
    let usage = text(&top.stdout);
    let publisher = usage.find("publisher-pass").expect("publisher-pass listed");
    let revoke = usage
        .find("revoke-publisher-pass")
        .expect("revoke-publisher-pass listed");
    assert!(publisher < revoke, "{usage}");

    let portable = Command::new(env!("CARGO_BIN_EXE_infuser-publisher"))
        .arg("--help")
        .output()?;
    assert!(portable.status.success());
    assert!(!text(&portable.stdout).contains("revoke-publisher-pass"));
    assert!(!text(&portable.stdout).contains("publisher-pass"));
    let rejected = Command::new(env!("CARGO_BIN_EXE_infuser-publisher"))
        .args(["revoke-publisher-pass", config.to_str().unwrap(), pond_id])
        .output()?;
    assert!(!rejected.status.success());
    Ok(())
}
