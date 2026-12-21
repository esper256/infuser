use anyhow::Result;
use infuser::server_package::{Recipe, SOURCE_BYTES, SOURCE_FILE_BYTES, executable::*};
use serde_json::json;
use std::{fs, path::Path};

fn recipe() -> Recipe {
    serde_json::from_value(
        json!({"runtime":"executable","platform":X86_64.platform,"entry":"duel"}),
    )
    .unwrap()
}

// A synthetic header is enough to exercise parsing. Never execute these bytes.
fn elf() -> Vec<u8> {
    let mut bytes = vec![0u8; 256];
    bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    bytes[16] = 2;
    bytes[18] = 62;
    bytes[20] = 1;
    bytes[24] = 224;
    bytes[32] = 64;
    bytes[52] = 64;
    bytes[54] = 56;
    bytes[56] = 1;
    bytes[64] = 1;
    bytes[68] = 5;
    bytes[97] = 1;
    bytes[105] = 1;
    bytes
}

#[test]
fn publisher_checks_the_destination_independently_of_its_own_cpu() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut r = recipe();
    for (target, other, machine) in [(ARM64, X86_64, 183), (X86_64, ARM64, 62)] {
        r.platform = Some(target.platform.into());
        target.check_recipe(&r)?;
        require_host(&r, &[target.capability()])?;
        assert!(other.check_recipe(&r).is_err());
        assert!(require_host(&r, &[other.capability()]).is_err());
        let mut bytes = elf();
        bytes[18] = machine;
        fs::write(tmp.path().join("duel"), bytes)?;
        Inventory::scan(&r, tmp.path())?;
        r.platform = Some(other.platform.into());
        assert!(Inventory::scan(&r, tmp.path()).is_err());
    }
    r.platform = Some("linux-unknown".into());
    assert!(Inventory::scan(&r, tmp.path()).is_err());
    Ok(())
}

#[test]
fn static_elf_and_pie_with_bounded_headers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("duel");
    let mut bytes = elf();
    fs::write(&file, &bytes)?;
    check_elf(&file, X86_64)?;
    bytes[16] = 3;
    bytes[56] = 2;
    bytes[120] = 2;
    bytes[128] = 176;
    bytes[152] = 32;
    fs::write(&file, &bytes)?;
    check_elf(&file, X86_64)?;
    for (offset, value) in [
        (0, 0),
        (4, 1),
        (5, 2),
        (7, 9),
        (16, 1),
        (18, 183),
        (39, 255),
        (56, 255),
        (68, 4),
        (80, 1),
        (112, 3),
        (120, 3),
        (152, 100),
        (176, 1),
    ] {
        let mut invalid = bytes.clone();
        invalid[offset] = value;
        fs::write(&file, invalid)?;
        assert!(
            check_elf(&file, X86_64).is_err(),
            "accepted mutation at {offset}"
        );
    }
    for n in [0, 63, 64, 120, 207, 255] {
        fs::write(&file, &bytes[..n])?;
        assert!(check_elf(&file, X86_64).is_err());
    }
    Ok(())
}

#[test]
fn executable_requires_matching_host_and_exact_paths() -> Result<()> {
    let r = recipe();
    require_host(&r, &[X86_64.capability()])?;
    for field in [
        "version",
        "platform",
        "abi",
        "runtime",
        "max_entry_bytes",
        "port",
    ] {
        let mut host = X86_64.capability();
        host.as_object_mut().unwrap().remove(field);
        assert!(require_host(&r, &[host]).is_err());
    }
    assert_eq!(file_limit(&r, "duel"), SOURCE_BYTES);
    for path in ["duel/other", "DUEL", "nested/duel", "./duel"] {
        assert_eq!(file_limit(&r, path), SOURCE_FILE_BYTES as u64);
    }
    for file in [
        "credentials.json",
        "x/A.CREDENTIALS.JSON",
        ".env",
        "foo/id_ed25519",
        "data/secret.pem",
        "data/a.",
        "a//b",
        "../foo",
        "a\\b",
        "foo/ bar",
        "Dockerfile",
    ] {
        assert!(!valid_path(file), "{file}");
    }
    let project = tempfile::tempdir()?;
    let p = project.path();
    fs::create_dir(p.join("private"))?;
    assert_eq!(root(p, Path::new("private"))?, p.join("private"));
    for bad in [".", "private/../private", "/tmp"] {
        assert!(root(p, Path::new(bad)).is_err());
    }
    Ok(())
}

#[test]
fn sealed_bytes_are_exact() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let entry = dir.join("duel");
    let data = dir.join("rules");
    fs::write(&entry, elf())?;
    fs::write(&data, b"one")?;
    let r = recipe();
    let files = Inventory::scan(&r, dir)?;
    assert_eq!(files.read_upload(&data, "rules")?, b"one");
    files.verify(dir, &r)?;
    let public = tempfile::tempdir()?;
    let copy = public.path().join("copied.bin");
    let exports = vec![("copied.bin".into(), copy.clone())];
    fs::copy(&entry, &copy)?;
    assert!(files.public_hashes(dir, &exports).is_err());
    fs::copy(&data, &copy)?;
    assert!(files.public_hashes(dir, &exports).is_err());
    fs::write(&copy, b"public bytes")?;
    files.public_hashes(dir, &exports)?;
    fs::write(&data, b"two")?;
    assert!(files.read_upload(&data, "rules").is_err());
    assert!(files.verify(dir, &r).is_err());
    fs::remove_file(&data)?;
    assert!(files.verify(dir, &r).is_err());
    fs::write(&data, b"one")?;
    let extra = dir.join("extra");
    fs::write(&extra, b"extra")?;
    assert!(files.verify(dir, &r).is_err());
    fs::remove_file(extra)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&entry, dir.join("alias"))?;
        assert!(Inventory::scan(&r, dir).is_err());
        fs::remove_file(dir.join("alias"))?;
        fs::hard_link(&entry, dir.join("copy"))?;
        assert!(Inventory::scan(&r, dir).is_err());
        fs::remove_file(dir.join("copy"))?;
        symlink(dir, dir.join("subdir"))?;
        assert!(root(dir, Path::new("subdir")).is_err());
        fs::remove_file(dir.join("subdir"))?;
    }
    fs::File::create(&data)?.set_len(SOURCE_FILE_BYTES as u64 + 1)?;
    assert!(Inventory::scan(&r, dir).is_err());
    fs::remove_file(data)?;
    fs::OpenOptions::new()
        .write(true)
        .open(&entry)?
        .set_len(SOURCE_BYTES + 1)?;
    assert!(Inventory::scan(&r, dir).is_err());
    Ok(())
}

#[test]
#[ignore = "set INFUSER_STATIC_SERVERS to a path list of locally compiled static Linux fixtures for this host"]
fn compiled_exports() -> Result<()> {
    let files = std::env::var_os("INFUSER_STATIC_SERVERS").unwrap();
    for binary in std::env::split_paths(&files) {
        check_elf(&binary, Target::host()?)?;
        println!("Verified {}", binary.display());
    }
    Ok(())
}

#[test]
fn queue_uses_exact_base_and_shared_budget() -> Result<()> {
    use infuser::{
        config::Config,
        server_package::{Job, Phase, Seal, budget},
    };
    let digest = format!("sha256:{}", "b".repeat(64));
    let settings = format!(
        "[controller.executable_packaging]\nbase_image={digest:?}\nimage_budget_mb=512\n[controller.node_packaging]\nimages={{'22'='node@{digest}'}}\nimage_budget_mb=512"
    );
    let cfg: Config = toml::from_str(&settings)?;
    cfg.validate()?;
    assert_eq!(budget(&cfg.controller), 512);
    let malformed: Config =
        toml::from_str(&settings.replacen(&digest, &format!("sha256:other@{digest}"), 1))?;
    assert!(malformed.validate().is_err());
    let bad: Config = toml::from_str(&settings.replacen("=512", "=1024", 1))?;
    assert!(bad.validate().is_err());
    let mut job = Job::new(recipe());
    job.state = Phase::Queued;
    job.seal = Some(Seal {
        base_image: digest.clone(),
        recipe_version: VERSION,
        sha256: Default::default(),
    });
    assert!(job.blocked(&cfg, None));
    assert!(job.blocked(&cfg, Some("different")));
    assert!(!job.blocked(&cfg, Some(&digest)));
    for path in ["BIN/other", "bin", "bin/duel/sub", "bin/DUEL"] {
        assert!(conflicts("bin/duel", path));
    }
    assert!(!conflicts("bin/duel", "bin/other"));
    assert!(!conflicts("bin/duel", "bin/duel"));
    Ok(())
}
