//! Author tools never publish or run project build scripts.
use super::*;
use std::{fs, io::Write};

pub(super) const HELP:&str="Usage: infuser sdk init [PROJECT] --engine web|godot --target 1
       infuser sdk check PROJECT (--offline | --credentials FILE) [--web-dir DIR] [--ca-cert FILE] [--playtest]
       infuser sdk sandbox [PROJECT] [--web-dir DIR] [--node-server | --executable-server | --server-port PORT] [--peerjs-port PORT] [--godot] [--no-records]
Sandbox serves a trusted export on loopback with disposable saves. --node-server runs the declared Node server. --godot enables native Godot source play.
--executable-server requires Docker and a staged INFUSER_EXECUTABLE_BASE image ID.
Init creates a starter in an empty directory. Existing games get a migration preview.
Playtest explicitly runs a trusted web export in Playwright with disposable storage.";

const GODOT: &[(&str, &str)] = &[
    (
        "project.godot",
        include_str!("../../sdk/starter/project.godot"),
    ),
    ("main.gd", include_str!("../../sdk/starter/main.gd")),
    ("main.tscn", include_str!("../../sdk/starter/main.tscn")),
    (
        "export_presets.cfg",
        include_str!("../../examples/godot-web/export_presets.cfg"),
    ),
    (
        "addons/infuser/infuser.gd",
        include_str!("../../examples/godot-web/addons/infuser/infuser.gd"),
    ),
    (
        "addons/infuser/play_pipe.gd",
        include_str!("../../examples/godot-web/addons/infuser/play_pipe.gd"),
    ),
    (
        "addons/infuser/save_conflict.gd",
        include_str!("../../examples/godot-web/addons/infuser/save_conflict.gd"),
    ),
    (
        "addons/infuser/bridge.js",
        include_str!("../../examples/godot-web/addons/infuser/bridge.js"),
    ),
];
const WEB: &[(&str, &str)] = &[
    (
        "web/index.html",
        include_str!("../../sdk/starter/index.html"),
    ),
    ("web/style.css", include_str!("../../sdk/starter/style.css")),
    ("web/game.js", include_str!("../../sdk/starter/game.js")),
    (
        "web/checkpoint.js",
        include_str!("../../sdk/starter/checkpoint.js"),
    ),
];

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    fs::File::create_new(path)?.write_all(bytes)?;
    Ok(())
}

fn init(project: &Path, args: &[String]) -> Result<()> {
    ensure!(option(args, "--target").as_deref() == Some("1"), "{HELP}");
    let godot = match option(args, "--engine").as_deref() {
        Some("web") => false,
        Some("godot") => true,
        _ => anyhow::bail!("{HELP}"),
    };
    let config = project.join(AUTHORING_MANIFEST);
    fs::create_dir_all(project)?;
    if fs::read_dir(project)?.next().transpose()?.is_some() {
        let settings: Value = if config.exists() {
            serde_json::from_slice(&fs::read(config)?)?
        } else {
            json!({})
        };
        let declaration = settings
            .get("sdk")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?;
        // Init can run before an export exists. Never infer Wasm from source
        // files such as Cargo.toml, which may belong to a build tool.
        let native = ["native_windows", "native_linux"]
            .iter()
            .any(|k| settings[*k].is_string());
        let mut files = Vec::new();
        if !native {
            let export = settings["web_dir"]
                .as_str()
                .or_else(|| match project_engine(project) {
                    "vite" => Some(VITE_EXPORT),
                    "web" => Some("."),
                    _ => None,
                });
            if let Some(root) = export
                .map(|dir| project.join(dir))
                .filter(|dir| dir.join("index.html").is_file())
            {
                walk(&root, &root, &mut files)?;
            } else {
                println!("No built Web export found. Check SDK eligibility again after exporting.");
            }
        }
        let managed = settings.get("sessions").is_some()
            && authoring_manifest(&settings, "check-game", args)
                .is_ok_and(|(_, manifest)| manifest.dedicated_sessions());
        let scope = crate::sdk_contract::export_scope(
            managed,
            !settings["multiplayer"].is_null() || settings["solo_runtime"] == "shared_server",
            files
                .iter()
                .map(|(path, _)| path.as_str())
                .chain(native.then_some(infuser_native_protocol::MANIFEST)),
        );
        let route = crate::sdk_contract::migration(declaration.as_ref(), scope.deferral());
        println!("Existing project unchanged.");
        match route["status"].as_str() {
            Some("current") => {
                println!("Already targeting SDK 1.0.");
                return Ok(());
            }
            Some("deferred") => {
                println!("{}", route["reason"].as_str().unwrap());
                return Ok(());
            }
            _ => {}
        }
        println!(
            "{} → SDK {}. Read docs/sdk-upgrades.md#{}",
            route["from"].as_str().unwrap(),
            route["current"].as_str().unwrap(),
            route["guide"].as_str().unwrap()
        );
        for change in route["changes"].as_array().unwrap() {
            println!("- {}", change.as_str().unwrap());
        }
        let mut sdk = settings.get("sdk").cloned().unwrap_or(json!({}));
        let fields = sdk.as_object_mut().context("sdk must be an object")?;
        fields.remove("major");
        fields.remove("api_major");
        fields.insert("target".into(), json!(1));
        println!(
            "Proposed infuser.game.json change\n- sdk = {}\n+ sdk = {sdk}\nRead docs/sdk-upgrades.md and test previous saves before changing targets.",
            settings["sdk"]
        );
        return Ok(());
    }
    let settings = json!({
        "title":"Lantern Sprint","play_modes":["solo"],"web_dir":if godot{"export"}else{"web"},
        "sdk":{"target":1,"required_capabilities":["identity.v1","cloud_checkpoints.v1"],"features":{
            "achievements.v1":{"items":[{"id":"lap","name":"First lap"}]},
            "bests.v1":{"items":[{"id":"lights","label":"Lights","unit":"count","order":"max","rules":1}]}
        }},
        "cloud_saves":{"groups":[{"id":"race","label":"Race","files":[{"path":"race.json","format":"json"}]}]}
    });
    authoring_manifest(&settings, "lantern-sprint", args)?;
    for (name, body) in if godot { GODOT } else { WEB } {
        write_new(&project.join(name), body.as_bytes())?;
    }
    if godot {
        write_new(&project.join("export/.gdignore"), b"")?;
    }
    write_new(&config, &serde_json::to_vec_pretty(&settings)?)?;
    println!(
        "Created SDK 1.0 starter in {}. Build the export and run infuser sdk check PROJECT --offline.",
        project.display()
    );
    Ok(())
}

async fn host(args: &[String], path: &str) -> Result<Value> {
    let connection: Connection = serde_json::from_slice(&fs::read(path)?)?;
    let url = reqwest::Url::parse(&connection.api_url)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Expected an HTTPS API URL"
    );
    let http = http_client(args, 30)?;
    let result = response(
        http.get(format!(
            "{}/api/publisher/capabilities",
            connection.api_url.trim_end_matches('/')
        ))
        .bearer_auth(connection.token)
        .send()
        .await?,
    )
    .await?;
    ensure!(
        result["app_id"] == connection.app_id,
        "Publisher returned a different app ID"
    );
    Ok(result)
}

pub async fn command(args: &[String]) -> Result<()> {
    if has(args, "--help") || has(args, "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let project = Path::new(
        args.get(2)
            .filter(|s| !s.starts_with('-'))
            .map_or(".", String::as_str),
    );
    if args.get(1).is_some_and(|s| s == "sandbox") {
        return sandbox::run(project, args).await;
    }
    if args.get(1).is_some_and(|s| s == "init") {
        return init(project, args);
    }
    ensure!(
        args.get(1).is_some_and(|s| s == "check")
            && (has(args, "--offline") != has(args, "--credentials")),
        "{HELP}"
    );
    let settings: Value = serde_json::from_slice(
        &fs::read(project.join(AUTHORING_MANIFEST)).context("Missing infuser.game.json")?,
    )?;
    let (_, manifest) = authoring_manifest(&settings, "check-game", args)?;
    let sdk = manifest
        .sdk
        .as_ref()
        .filter(|s| s.target == Some(1))
        .context("sdk check tests target 1 only. For preview exports use infuser validate-game infuser.game.json and test each export. See docs/sdk-upgrades.md before migrating.")?;
    let caps = if has(args, "--credentials") {
        let caps = host(args, &option(args, "--credentials").context(HELP)?).await?;
        sdk.verify_host(&caps["sdk_contract"])?;
        sdk.admit(&caps["sdk"])?;
        Some(caps)
    } else {
        None
    };
    let mut exports = Vec::new();
    for (key, platform) in [
        ("native_linux", "linux-x86_64"),
        ("native_windows", "windows-x86_64"),
    ] {
        if let Some(value) = settings.get(key) {
            ensure!(
                key == "native_linux",
                "Windows target 1 is not certified. Preserve every platform on preview until it is supported."
            );
            eprintln!(
                "Linux target 1 is experimental. The installed Flatpak has not been verified. Keep production desktop exports on preview."
            );
            if let Some(caps) = &caps {
                ensure!(
                    caps["sdk_contract"]["native"][platform]["pipe"] == 1,
                    "Host lacks {platform} SDK support"
                );
            }
            exports.push((
                platform.to_owned(),
                project.join(value.as_str().context("Expected native directory name")?),
            ));
        }
    }
    let only = settings["native_only"] == true;
    ensure!(
        !only || !exports.is_empty(),
        "native_only needs a native directory"
    );
    let mut files = Vec::new();
    let mut bytes = 0;
    if !exports.is_empty() {
        ensure!(
            project.join("project.godot").is_file()
                && manifest.multiplayer.is_none()
                && matches!(
                    manifest.solo_runtime,
                    Some(crate::manifest::SoloRuntime::ClientOnly)
                ),
            "Native requires client-only Godot"
        );
        let pack = crate::native::pack(&exports, only, crate::native::sdk_pipe(Some(sdk))?)?;
        walk(pack.path(), pack.path(), &mut files)?;
        let sizes = files
            .iter()
            .map(|(name, path)| Ok((name.clone(), path.metadata()?.len())))
            .collect::<Result<BTreeMap<_, _>>>()?;
        crate::native::validate(pack.path(), &sizes, Some(sdk))?;
        bytes += check_files(&files)?;
    }

    let mut count = files.len();
    if project.join("project.godot").is_file() {
        let cfg = fs::read_to_string(project.join("project.godot"))?;
        ensure!(
            cfg.contains("Infuser=\"*res://addons/infuser/infuser.gd\""),
            "Register the Infuser autoload in project.godot"
        );
        for (name, _) in GODOT.iter().filter(|(name, _)| name.starts_with("addons/")) {
            ensure!(
                project.join(name).is_file(),
                "Missing {name}. Copy the complete Infuser add-on."
            );
        }
    }
    if !only {
        let arg = option(args, "--web-dir");
        let dir = project.join(
            arg.as_deref()
                .or(settings["web_dir"].as_str())
                .unwrap_or_else(|| {
                    if project_engine(project) == "vite" {
                        VITE_EXPORT
                    } else {
                        "."
                    }
                }),
        );
        files.clear();
        ensure!(
            dir.is_dir(),
            "Missing Web export directory {}. Build first or set --web-dir.",
            dir.display()
        );
        walk(&dir, &dir, &mut files)?;
        let entry = fs::read_to_string(dir.join("index.html"))
            .context("Missing built index.html. Build first and check web_dir.")?;
        ensure!(
            !entry.contains("/_infuser/sdk.js") && !entry.contains("/_infuser/sdk/v1.js?"),
            "Remove stale or duplicate SDK imports in index.html"
        );
        bytes += check_files(&files)?;
        count += files.len();
        if has(args, "--playtest") {
            let isolated = isolated_export(
                &settings,
                project_engine(project),
                files.iter().map(|(name, _)| name.as_str()),
            );
            playtest(&dir, &settings, &files, isolated).await?;
        }
    } else {
        ensure!(!has(args, "--playtest"), "Playtest requires a Web export");
    }
    ensure!(
        count <= limits::FILE_COUNT && bytes <= limits::BUILD_BYTES,
        "Combined export exceeds build limits"
    );
    println!(
        "Target 1, SDK v1, API v1. Checked {count} files, {bytes} bytes. Nothing published. Verify controls, recovery and old saves in the game."
    );
    Ok(())
}

pub(super) fn check_files(files: &[(String, PathBuf)]) -> Result<u64> {
    let mut total = 0;
    for (name, path) in files {
        let size = path.metadata()?.len();
        ensure!(
            size <= limits::FILE_BYTES,
            "{name} exceeds the per-file limit"
        );
        total += size;
    }
    Ok(total)
}
async fn playtest(
    dir: &Path,
    settings: &Value,
    files: &[(String, PathBuf)],
    isolated: bool,
) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            include_str!("../../sdk/check.mjs"),
        ])
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Playtest requires Node 24 and Playwright Chromium")?;
    let fixture = json!({"isolated":isolated,"files":files.iter().map(|(name,_)|name).collect::<Vec<_>>(),"root":dir.canonicalize()?,"manifest":{"sdk":settings["sdk"],"cloud_saves":settings["cloud_saves"]},"modules":{
        "v1.js":concat!(include_str!("../../sdk/v1/infuser.js"),"\n",include_str!("../../sdk/v1/pilot.js")),
        "v1/gamepads.js":include_str!("../../web/gamepad-layout.js"),
        "v1/device.js":include_str!("../../sdk/v1/device.js"),
        "v1/device-store.js":include_str!("../../sdk/v1/device-store.js"),
        "v1/session-fetch.js":include_str!("../../sdk/v1/session-fetch.js"),
        "v1/cloud.js":include_str!("../../sdk/v1/cloud.js")
    }});
    let mut input = child.stdin.take().unwrap();
    input.write_all(&serde_json::to_vec(&fixture)?).await?;
    drop(input);
    ensure!(child.wait().await?.success(), "Browser export check failed");
    Ok(())
}
