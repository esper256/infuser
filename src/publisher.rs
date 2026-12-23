//! Agent-facing workflow: an existing web project plus a private connection file.
pub mod local_node;
mod sandbox;
pub mod sdk;
use crate::{
    artifact::{self, ReuseFile},
    publish_limits as limits,
    server_package::executable,
    store::secret,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
};

const PACKAGING_WAIT_SECONDS: u64 = 1800;
const AUTHORING_MANIFEST: &str = "infuser.game.json";

#[derive(Deserialize)]
struct Connection {
    api_url: String,
    app_id: String,
    token: String,
}

#[derive(Default)]
struct UploadPlan {
    uploads: BTreeMap<String, String>,
    reused: Vec<(PathBuf, u64, std::time::SystemTime)>,
}

// An advertised but failed reuse request must not silently turn into a full
// upload. Only a successful response can identify the remaining files.
async fn plan_uploads(
    http: &reqwest::Client,
    token: &str,
    build_url: &str,
    files: &[(String, PathBuf)],
    checked: &BTreeMap<String, String>,
) -> Result<UploadPlan> {
    println!("Checking {} files for reuse…", files.len());
    let mut plan = UploadPlan::default();
    let mut upload_bytes = 0;
    for batch in files.chunks(limits::REUSE_BATCH) {
        let mut entries = Vec::with_capacity(batch.len());
        let mut pending = BTreeMap::new();
        for (name, path) in batch {
            let metadata = path.metadata()?;
            let sha256 = match checked.get(name) {
                Some(hash) => hash.clone(),
                None => artifact::sha256_file(path).with_context(|| format!("hash {name}"))?,
            };
            entries.push(ReuseFile {
                path: name.clone(),
                bytes: metadata.len(),
                sha256: sha256.clone(),
            });
            pending.insert(name.as_str(), (path, metadata, sha256));
        }
        let reply = response(
            http.post(format!("{build_url}/reuse"))
                .bearer_auth(token)
                .json(&json!({"files":entries}))
                .send_to_infuser()
                .await?,
        )
        .await?;
        for value in reply["reused"]
            .as_array()
            .context("invalid file reuse response")?
        {
            let path = value.as_str().context("invalid reused path")?;
            let (local, metadata, _) = pending
                .remove(path)
                .with_context(|| format!("unknown or duplicate reused path: {path}"))?;
            plan.reused
                .push((local.clone(), metadata.len(), metadata.modified()?));
        }
        for (name, (_, metadata, digest)) in pending {
            upload_bytes += metadata.len();
            plan.uploads.insert(name.to_owned(), digest);
        }
    }
    let count = plan.uploads.len();
    let reused = plan.reused.len();
    let noun = |n| if n == 1 { "file" } else { "files" };
    println!(
        "Reused {reused} {} on Infuser. Uploading {count} {} ({upload_bytes} bytes)…",
        noun(reused),
        noun(count)
    );
    Ok(plan)
}

/// Entry-point recipes, with preview/experimental status stated in their labels.
pub fn supported_engines() -> Value {
    json!([{"id":"threejs-vite","label":"Three.js / Vite"},{"id":"web","label":"plain HTML/JavaScript"},{"id":"godot-web","label":"Godot web (preview)"},{"id":"unity-web","label":"Unity Web (experimental)"},{"id":"godot-native","label":"Godot desktop single-player (preview)"}])
}
trait PublicationRequest {
    async fn send_to_infuser(self) -> Result<reqwest::Response>;
}
impl PublicationRequest for reqwest::RequestBuilder {
    async fn send_to_infuser(self) -> Result<reqwest::Response> {
        for attempt in 0..=10 {
            let response = self
                .try_clone()
                .context("publication request cannot be retried")?
                .send()
                .await?;
            let delay = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            if response.status() != reqwest::StatusCode::SERVICE_UNAVAILABLE
                || delay.is_none()
                || attempt == 10
            {
                return Ok(response);
            }
            tokio::time::sleep(std::time::Duration::from_secs(delay.unwrap().min(3))).await;
        }
        unreachable!()
    }
}
async fn response(r: reqwest::Response) -> Result<Value> {
    let status = r.status();
    let value: Value = r
        .json()
        .await
        .context("Infuser returned a non-JSON response")?;
    let code = value["error"]["code"]
        .as_str()
        .or_else(|| value["code"].as_str())
        .map(|c| format!(" ({c})"))
        .unwrap_or_default();
    ensure!(
        status.is_success(),
        "{}{code}: {}",
        status,
        value["error"]["message"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .unwrap_or("request failed")
    );
    Ok(value)
}
fn option(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}
fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}
fn play_modes_label(modes: &[crate::manifest::PlayMode]) -> String {
    modes
        .iter()
        .map(|mode| match mode {
            crate::manifest::PlayMode::Solo => "solo",
            crate::manifest::PlayMode::Multiplayer => "multiplayer",
        })
        .collect::<Vec<_>>()
        .join(", ")
}
fn live_hosting_drop_warning(
    capabilities: &Value,
    parsed: &crate::manifest::Manifest,
    has_server: bool,
) -> Option<String> {
    let live = capabilities.get("active_build")?;
    let live_modes = live.get("play_modes")?.as_array()?;
    let live_multiplayer = live_modes
        .iter()
        .any(|mode| mode.as_str() == Some("multiplayer"));
    let live_server = live.get("server").and_then(Value::as_bool).unwrap_or(false);
    let next_multiplayer = parsed
        .play_modes
        .contains(&crate::manifest::PlayMode::Multiplayer);
    dropped_live_hosting_message(
        live_multiplayer,
        live_server,
        next_multiplayer,
        has_server,
        live_modes,
        &parsed.play_modes,
    )
}
fn dropped_live_hosting_message(
    live_multiplayer: bool,
    live_server: bool,
    next_multiplayer: bool,
    next_server: bool,
    live_modes: &[Value],
    next_modes: &[crate::manifest::PlayMode],
) -> Option<String> {
    let drops_multiplayer = live_multiplayer && !next_multiplayer;
    let drops_server = live_server && !next_server;
    if !drops_multiplayer && !drops_server {
        return None;
    }
    let dropped = match (drops_multiplayer, drops_server) {
        (true, true) => "multiplayer and the game server",
        (true, false) => "multiplayer",
        (false, true) => "the game server",
        (false, false) => unreachable!(),
    };
    let live = live_modes
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "this publish drops {dropped} that the current live build has (live play modes: {live}; this build: {}). Online matches will stop working unless that change is intentional.",
        play_modes_label(next_modes)
    ))
}
fn print_publish_warnings(promotion: &Value, already_warned: bool) {
    if already_warned {
        return;
    }
    let Some(warnings) = promotion["warnings"].as_array() else {
        return;
    };
    for warning in warnings {
        if warning["code"] == "drops_live_hosting"
            && let Some(message) = warning["message"].as_str()
        {
            println!("Warning: {message}");
        }
    }
}
/// Same budget the server applies to a Content-Length of this size. reqwest sends
/// that length, so the client timeout and the server deadline agree.
fn upload_timeout(bytes: u64) -> std::time::Duration {
    std::time::Duration::from_secs(limits::upload_budget_seconds(bytes))
}
fn http_client(args: &[String], timeout: u64) -> Result<reqwest::Client> {
    let mut client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::none());
    if has(args, "--ca-cert") {
        let path = option(args, "--ca-cert").context("--ca-cert requires a PEM file")?;
        let pem = std::fs::read(path).context("cannot read private CA certificate")?;
        client = client.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }
    Ok(client.build()?)
}

const VITE_EXPORT: &str = "dist";

fn isolated_export<'a>(
    settings: &Value,
    engine: &str,
    mut paths: impl Iterator<Item = &'a str>,
) -> bool {
    settings["cross_origin_isolation"]
        .as_bool()
        .unwrap_or_else(|| engine == "godot" || paths.any(|n| n.ends_with(".pck")))
}

fn project_engine(project: &Path) -> &'static str {
    let package: Value = std::fs::read(project.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(json!({}));
    if project.join("project.godot").exists() {
        "godot"
    } else if project.join("ProjectSettings/ProjectVersion.txt").is_file()
        || project.join("Assets").is_dir() && project.join("ProjectSettings").is_dir()
    {
        "unity"
    } else if package["devDependencies"]["vite"].is_string()
        || package["dependencies"]["vite"].is_string()
    {
        "vite"
    } else {
        "web"
    }
}

pub(crate) fn walk(root: &Path, path: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        // A plain-web export can also be the source project. Ship only the
        // delivery image from this reserved directory, never its art masters.
        if path == root.join("infuser-art") && name != "card-hero.webp" {
            continue;
        }
        let kind = entry.file_type()?;
        ensure!(
            !kind.is_symlink(),
            "export contains a symlink: {}",
            entry.path().display()
        );
        if kind.is_dir() {
            walk(root, &entry.path(), out)?;
        } else if kind.is_file() {
            ensure!(
                !name.ends_with(".credentials.json")
                    && !name.ends_with(".secret")
                    && !name.ends_with(".map"),
                "remove secrets/source maps from export: {name}"
            );
            let relative = entry
                .path()
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((relative, entry.path()));
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn plain_web_export_keeps_art_sources_local() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    std::fs::create_dir_all(root.join("infuser-art/source"))?;
    for name in [
        "index.html",
        crate::card_art::PATH,
        "infuser-art/README.md",
        "infuser-art/source/master.png",
    ] {
        std::fs::write(root.join(name), b"fixture")?;
    }
    let mut files = Vec::new();
    walk(root, root, &mut files)?;
    let mut names: Vec<_> = files.into_iter().map(|(name, _)| name).collect();
    names.sort();
    assert_eq!(names, vec!["index.html", crate::card_art::PATH]);
    Ok(())
}

const CONNECT_HELP: &str =
    "Usage: infuser connect --server HTTPS_ORIGIN --app APP_ID [--output FILE] [--ca-cert PEM_FILE]
Reads the one-time setup code from stdin.";
const PUBLISH_HELP: &str = "Usage: infuser publish CONNECTION.credentials.json PROJECT [--solo] [--web-dir EXPORT] [--native-linux EXPORT] [--native-windows EXPORT] [--native-only] [--godot EXECUTABLE] [--title TITLE] [--preview | --beta] [--allow-duplicate-title] [--ca-cert PEM_FILE]
Reads infuser.game.json from PROJECT when present. --solo publishes an exclusively single-player build; omit it when the game has multiplayer. Use --beta to keep a build private to its uploader.";
const UNPUBLISH_HELP: &str =
    "Usage: infuser unpublish CONNECTION.credentials.json [--ca-cert PEM_FILE]
Removes the game from the library without deleting builds or saves.";
const VALIDATE_HELP: &str = "Usage: infuser validate-game MANIFEST [--app APP_ID] [--solo] [--title TITLE]
Use the name infuser.game.json for an authoring manifest; other names are treated as stored manifests. No build or upload. The optional flags apply to authoring only. --solo is only for an exclusively single-player game.";

pub fn show_help(args: &[String]) -> bool {
    if !args
        .get(1)
        .is_some_and(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        return false;
    }
    let usage = match args[0].as_str() {
        "sdk" => sdk::HELP,
        "connect" => CONNECT_HELP,
        "publish" => PUBLISH_HELP,
        "unpublish" => UNPUBLISH_HELP,
        "validate-game" => VALIDATE_HELP,
        _ => return false,
    };
    println!("{usage}");
    true
}

pub fn publisher_usage() {
    println!(
        "Infuser publishing CLI

{CONNECT_HELP}

{PUBLISH_HELP}

{UNPUBLISH_HELP}

{VALIDATE_HELP}\n\n{}",
        sdk::HELP
    );
}

fn authoring_manifest(
    settings: &Value,
    app_id: &str,
    args: &[String],
) -> Result<(Value, crate::manifest::Manifest)> {
    ensure!(
        settings.is_object(),
        "authoring manifest must be a JSON object"
    );
    let title = option(args, "--title")
        .or_else(|| settings["title"].as_str().map(str::to_owned))
        .unwrap_or_else(|| {
            app_id
                .split('-')
                .map(|s| {
                    let mut c = s.chars();
                    c.next()
                        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" ")
        });
    let modes = if has(args, "--solo") {
        let declares_multiplayer = settings
            .get("play_modes")
            .and_then(Value::as_array)
            .is_some_and(|modes| {
                modes
                    .iter()
                    .any(|mode| mode.as_str() == Some("multiplayer"))
            })
            || settings
                .get("multiplayer")
                .is_some_and(|value| !value.is_null());
        ensure!(
            !declares_multiplayer,
            "--solo publishes an exclusively single-player build, but infuser.game.json declares multiplayer. Omit --solo to keep the game's play modes."
        );
        json!(["solo"])
    } else {
        settings.get("play_modes").cloned().context("Put play_modes in infuser.game.json. Include multiplayer settings when the game has online play. Use --solo only for an exclusively single-player game. Infuser never guesses multiplayer topology.")?
    };
    let solo = modes.as_array().is_some_and(|a| a.contains(&json!("solo")));
    let mut manifest = json!({"schema_version":1,"app_id":app_id,"title":title,"tags":settings.get("tags").cloned().unwrap_or(json!([])),"play_modes":modes,"solo_runtime":if solo{settings.get("solo_runtime").cloned().unwrap_or(json!("client_only"))}else{Value::Null},"multiplayer":settings.get("multiplayer").cloned().unwrap_or(Value::Null)});
    if let Some(saves) = settings.get("cloud_saves") {
        manifest["cloud_saves"] = saves.clone();
    }
    if let Some(start) = settings.get("server_start") {
        manifest["server_start"] = start.clone();
    }
    if let Some(intents) = settings.get("launch_intents") {
        manifest["launch_intents"] = intents.clone();
    }
    if let Some(sdk) = settings.get("sdk") {
        manifest["sdk"] = sdk.clone();
    }
    for field in ["sessions", "server_connection", "orientation", "resolution"] {
        if let Some(value) = settings.get(field) {
            manifest[field] = value.clone();
        }
    }
    let parsed: crate::manifest::Manifest = serde_json::from_value(manifest.clone())?;
    parsed.validate()?;
    Ok((manifest, parsed))
}

pub fn validate_game(args: &[String]) -> Result<()> {
    let path = args.get(1).context(VALIDATE_HELP)?;
    let value: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    // Publish always reads this filename. Its authoring file is allowed to
    // contain server-assigned fields; publish supplies their real values.
    if Path::new(path)
        .file_name()
        .is_none_or(|name| name != AUTHORING_MANIFEST)
    {
        ensure!(
            args.len() == 2,
            "authoring options do not apply to a stored manifest"
        );
        let manifest: crate::manifest::Manifest = serde_json::from_value(value)?;
        manifest.validate()?;
        println!("Game manifest valid. Check installation capabilities before publishing.");
    } else {
        let app = if has(args, "--app") {
            option(args, "--app").context("--app requires an app ID")?
        } else {
            "validation-game".into()
        };
        authoring_manifest(&value, &app, args)?;
        println!(
            "Game authoring manifest valid. Export files and installation capabilities were not checked."
        );
    }
    Ok(())
}

pub async fn run(args: &[String]) -> Result<()> {
    let connection_path = args.get(1).context(if args[0] == "unpublish" {
        UNPUBLISH_HELP
    } else {
        PUBLISH_HELP
    })?;
    let connection: Connection = serde_json::from_slice(&std::fs::read(connection_path)?)?;
    let url = reqwest::Url::parse(&connection.api_url)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "connection requires an HTTPS API URL"
    );
    ensure!(
        crate::config::slug(&connection.app_id),
        "invalid app ID in connection file"
    );
    let api = connection.api_url.trim_end_matches('/');
    // File PUTs override this. Publish stays here: that call waits while the
    // server precompresses files of 64 MiB and under.
    let http = http_client(args, limits::REQUEST_SECONDS)?;
    if args[0] == "unpublish" {
        response(
            http.delete(format!("{api}/api/publisher/apps/{}", connection.app_id))
                .bearer_auth(&connection.token)
                .send_to_infuser()
                .await?,
        )
        .await?;
        println!("Game removed from the library. Builds and saves are retained.");
        return Ok(());
    }
    let project = Path::new(
        args.get(2)
            .context("project or exported web folder required")?,
    )
    .canonicalize()?;
    let config_path = project.join(AUTHORING_MANIFEST);
    let settings: Value = if config_path.exists() {
        serde_json::from_slice(&std::fs::read(config_path)?)?
    } else {
        json!({})
    };
    let engine = project_engine(&project);
    let (mut manifest, parsed) = authoring_manifest(&settings, &connection.app_id, args)?;
    let title = &parsed.title;
    let mut server = settings.get("server").cloned().unwrap_or(Value::Null);
    let mut server_source = None;
    let mut recipe = None;
    if server.get("runtime").is_some() {
        let dir = server
            .get("dir")
            .and_then(Value::as_str)
            .context("managed server needs dir pointing at its source folder")?
            .to_owned();
        server
            .as_object_mut()
            .context("server must be an object")?
            .remove("dir");
        let declaration: crate::server_package::Recipe = serde_json::from_value(server)?;
        let source = if declaration.runtime == "executable" {
            let path = executable::root(&project, Path::new(&dir))?;
            ensure!(
                engine != "vite" || !path.starts_with(project.join("public")),
                "keep server.dir outside Vite public/"
            );
            path
        } else {
            project
                .join(dir)
                .canonicalize()
                .context("server source directory does not exist")?
        };
        ensure!(
            source.is_dir() && source.starts_with(&project),
            "server dir must be inside this project"
        );
        recipe = Some(declaration);
        server_source = Some(source);
        server = Value::Null;
    }
    let capabilities = response(
        http.get(format!("{api}/api/publisher/capabilities"))
            .bearer_auth(&connection.token)
            .send_to_infuser()
            .await?,
    )
    .await?;
    if capabilities["game_metadata"]["orientations"]
        .as_array()
        .is_some_and(|values| values.contains(&json!(parsed.orientation)))
    {
        manifest["orientation"] = json!(parsed.orientation);
    } else {
        ensure!(
            parsed.orientation == crate::manifest::Orientation::Landscape,
            "This Infuser server does not advertise portrait orientation support."
        );
        manifest.as_object_mut().unwrap().remove("orientation");
    }
    if parsed.resolution != crate::manifest::Resolution::Hd {
        if capabilities["game_metadata"]["resolutions"]
            .as_array()
            .is_some_and(|values| values.contains(&json!(parsed.resolution)))
        {
            manifest["resolution"] = json!(parsed.resolution);
        } else {
            ensure!(
                parsed.resolution != crate::manifest::Resolution::GameManaged,
                "This Infuser server does not advertise game-managed rendering. Update Infuser before publishing this build."
            );
            manifest.as_object_mut().unwrap().remove("resolution");
        }
    } else {
        manifest.as_object_mut().unwrap().remove("resolution");
    }
    if let Some(recipe) = &recipe {
        let packaging = &capabilities["server_packaging"];
        ensure!(
            packaging["version"] == 1 && packaging["enabled"] == true,
            "this Infuser has not enabled managed server packaging yet"
        );
        let recipes = packaging["recipes"]
            .as_array()
            .context("missing server recipes")?;
        if recipe.runtime == "executable" {
            executable::require_host(recipe, recipes)?;
        } else {
            let major = recipe.node_version()?;
            ensure!(
                recipes.iter().any(|r| r["runtime"] == "node"
                    && r["node_majors"]
                        .as_array()
                        .is_some_and(|versions| versions.contains(&json!(major)))),
                "requested Node recipe/version is unavailable on this Infuser"
            );
        }
    }
    if let Some(sdk) = &parsed.sdk {
        sdk.verify_host(&capabilities["sdk_contract"])?;
        sdk.admit(&capabilities["sdk"])?;
    }
    if let Some(saves) = &parsed.cloud_saves {
        ensure!(
            capabilities["cloud_checkpoints"]["version"] == 1,
            "this Infuser does not support declared cloud checkpoints yet"
        );
        for file in saves.groups.iter().flat_map(|group| &group.files) {
            ensure!(
                capabilities["cloud_checkpoints"]["formats"]
                    .as_array()
                    .is_some_and(|formats| formats.iter().any(|format| format == &file.format)),
                "this Infuser does not support cloud save format {}",
                file.format
            );
        }
    }
    if parsed.server_start.is_some() {
        ensure!(
            capabilities["runtime_sessions"]["version"] == 1,
            "this Infuser does not support on-demand server sessions yet"
        );
    }
    if let Some(m) = &parsed.multiplayer {
        if !parsed.launch_intents.is_empty() {
            ensure!(
                capabilities["launch_intents"]["version"] == 1,
                "this Infuser does not support Join friend launch intents yet"
            );
        }
        let mode = serde_json::to_value(&m.mode)?;
        ensure!(
            capabilities["multiplayer"][mode.as_str().unwrap()] == true,
            "this Infuser cannot host {} yet",
            mode
        );
    }
    println!("Detected {engine}. Preparing {title}…");
    println!("Play modes: {}.", play_modes_label(&parsed.play_modes));
    let has_server = recipe.is_some() || server.as_object().is_some();
    let mut warned_drop = false;
    if let Some(message) = live_hosting_drop_warning(&capabilities, &parsed, has_server) {
        println!("Warning: {message}");
        warned_drop = true;
    }
    let override_dir =
        option(args, "--web-dir").or_else(|| settings["web_dir"].as_str().map(str::to_owned));
    let native_only = has(args, "--native-only")
        || settings
            .get("native_only")
            .map(|v| v.as_bool().context("native_only must be a boolean"))
            .transpose()?
            .unwrap_or(false);
    let mut native_dirs = Vec::new();
    for (platform, flag, setting) in [
        ("linux-x86_64", "--native-linux", "native_linux"),
        ("windows-x86_64", "--native-windows", "native_windows"),
    ] {
        let path = if has(args, flag) {
            option(args, flag).with_context(|| format!("{flag} requires an export directory"))?
        } else if let Some(value) = settings.get(setting) {
            value
                .as_str()
                .with_context(|| format!("{setting} must be an export directory path"))?
                .to_owned()
        } else {
            continue;
        };
        ensure!(
            !path.trim().is_empty(),
            "{setting} requires an export directory path"
        );
        let dir = project.join(path);
        let mut entries = std::fs::read_dir(&dir).with_context(|| {
            format!("Cannot open {setting} export directory '{}'", dir.display())
        })?;
        ensure!(
            entries.next().transpose()?.is_some(),
            "{setting} export directory '{}' is empty",
            dir.display()
        );
        native_dirs.push((platform.to_owned(), dir));
    }
    ensure!(
        !native_only || !native_dirs.is_empty(),
        "native_only / --native-only requires a native export directory"
    );
    if !native_dirs.is_empty() {
        ensure!(
            engine == "godot",
            "native preview currently supports Godot exports"
        );
        ensure!(
            capabilities["native_delivery"]["version"] == 1,
            "this server needs native delivery support first"
        );
        ensure!(
            parsed.multiplayer.is_none()
                && matches!(
                    parsed.solo_runtime,
                    Some(crate::manifest::SoloRuntime::ClientOnly)
                ),
            "native preview supports client-only single-player games; keep multiplayer in the tested web export for now"
        );
    }
    let native = if native_dirs.is_empty() {
        None
    } else {
        let sdk_pipe = crate::native::sdk_pipe(parsed.sdk.as_ref())?;
        if let Some(version) = sdk_pipe {
            for (platform, _) in &native_dirs {
                ensure!(
                    capabilities["sdk_contract"]["native"][platform]["pipe"] == version,
                    "This host cannot launch target 1 on {platform}. Keep all exports on the preview SDK."
                );
            }
        }
        Some(crate::native::pack(&native_dirs, native_only, sdk_pipe)?)
    };
    let native_web = tempfile::tempdir()?;
    let mut godot_export = None;
    let export = if native_only {
        std::fs::write(
            native_web.path().join("index.html"),
            "<!doctype html><title>Infuser Play game</title><p>Open this game in Infuser Play from your Infuser Library.</p>",
        )?;
        native_web.path().to_path_buf()
    } else if let Some(dir) = override_dir {
        project.join(dir)
    } else if engine == "unity" {
        anyhow::bail!(
            "Unity project detected. Export Web using your existing Unity Editor, then publish with --web-dir <export-folder> (or set web_dir in infuser.game.json). Choose the folder containing index.html and Build/. Infuser does not upload Unity source projects or install an Editor."
        );
    } else if engine == "vite" {
        ensure!(
            project.join("node_modules").exists(),
            "Run npm ci (or the project's package manager install) first, then publish again."
        );
        let status = tokio::process::Command::new("npm")
            .args(["run", "build"])
            .current_dir(&project)
            .stdin(Stdio::null())
            .status()
            .await
            .context("npm is needed on the game-making machine, not the Infuser server")?;
        ensure!(status.success(), "Vite build failed");
        project.join(VITE_EXPORT)
    } else if engine == "godot" {
        let presets=std::fs::read_to_string(project.join("export_presets.cfg")).context("Add a Godot Web export preset, then publish again. The game-making agent can create it; no server/container configuration is needed.")?;
        let mut name = String::new();
        let mut web = None;
        for line in presets.lines() {
            if line.starts_with("[preset.") {
                name.clear();
            }
            if let Some(n) = line.strip_prefix("name=\"") {
                name = n.trim_end_matches('"').into();
            }
            if line == "platform=\"Web\"" {
                web = Some(name.clone());
                break;
            }
        }
        let preset = web
            .filter(|n| !n.is_empty())
            .context("No Web export preset found")?;
        let dir = tempfile::Builder::new()
            .prefix("infuser-export-")
            .tempdir()?;
        let export = dir.path().to_path_buf();
        godot_export = Some(dir);
        let binary = option(args, "--godot").unwrap_or_else(|| "godot".into());
        let status=tokio::process::Command::new(binary).args(["--headless","--path"]).arg(&project).args(["--export-release",&preset]).arg(export.join("index.html")).stdin(Stdio::null()).status().await.context("Install Godot with matching export templates, or use --web-dir with an existing export")?;
        ensure!(status.success(), "Godot Web export failed");
        export
    } else {
        project.clone()
    };
    let export = export.canonicalize().with_context(|| {
        format!(
            "Cannot open web export directory '{}'. Relative --web-dir paths are resolved from project '{}'; choose the built folder containing index.html.",
            export.display(), project.display()
        )
    })?;
    ensure!(
        export.join("index.html").is_file(),
        "Web export entry file not found: '{}'. Set --web-dir to the built folder containing index.html.",
        export.join("index.html").display()
    );
    ensure!(
        engine != "unity"
            || (!export.join("ProjectSettings").is_dir() && !export.join("Library").is_dir()),
        "This looks like a Unity source project, not a Web export: '{}'. Set --web-dir to the built folder containing index.html and Build/; do not publish Assets, ProjectSettings or Library.",
        export.display()
    );
    let unity_package = project.join("Packages/manifest.json");
    let unity_adapter = engine == "unity"
        && (project.join("Assets/Infuser").is_dir()
            || (unity_package.is_file()
                && serde_json::from_slice::<serde_json::Value>(&std::fs::read(&unity_package)?)
                    .context("Cannot parse Unity Packages/manifest.json")?
                    .get("dependencies")
                    .and_then(|dependencies| dependencies.get("org.infuser.unity-web"))
                    .is_some()));
    ensure!(
        engine != "unity" || !unity_adapter || export.join("infuser-unity.mjs").is_file(),
        "Unity adapter found, but the export is missing '{}'. Rebuild Web with the complete Infuser adapter and its Editor hook before publishing.",
        export.join("infuser-unity.mjs").display()
    );
    // Upload the export only. The project, node_modules and credentials never leave this machine.
    let mut files = Vec::new();
    walk(&export, &export, &mut files)?;
    let mut server_files = Vec::new();
    let mut inventory = None;
    if let (Some(source), Some(recipe)) = (&server_source, &recipe) {
        if recipe.runtime == "executable" {
            ensure!(
                !export.starts_with(source) && !source.starts_with(&export),
                "server.dir and web_dir must be disjoint"
            );
            // An export hook may have replaced a parent directory.
            ensure!(
                executable::root(&project, source.strip_prefix(&project)?)? == *source,
                "server.dir changed during export"
            );
            let bundle = executable::Inventory::scan(recipe, source)?;
            server_files.extend(
                bundle
                    .sizes
                    .keys()
                    .map(|name| (name.clone(), source.join(name))),
            );
            inventory = Some(bundle);
        } else {
            let web = export.canonicalize()?;
            ensure!(
                &web != source,
                "web export and server source must be separate directories; set web_dir to the public client export"
            );
            files.retain(|(_, path)| !path.starts_with(source));
            walk(source, source, &mut server_files)?;
            server_files.retain(|(_, path)| !path.starts_with(&web));
            ensure!(
                server_files.len() <= limits::FILE_COUNT,
                "too many server source files"
            );
            let mut server_bytes = 0;
            for (name, path) in &server_files {
                ensure!(
                    crate::server_package::source_path(name),
                    "exclude unsupported file from server source: {name}"
                );
                let size = path.metadata()?.len();
                ensure!(
                    size <= crate::server_package::SOURCE_FILE_BYTES as u64,
                    "server source file exceeds {} MiB: {name}",
                    crate::server_package::SOURCE_FILE_BYTES as u64 / limits::MIB
                );
                server_bytes += size;
            }
            ensure!(
                server_bytes <= crate::server_package::SOURCE_BYTES,
                "server source exceeds {} MiB",
                crate::server_package::SOURCE_BYTES / limits::MIB
            );
            ensure!(
                server_files.iter().any(|(name, _)| name == &recipe.entry),
                "server entry file is missing from its source folder"
            );
            crate::server_package::dependencies(
                &std::fs::read(source.join("package.json"))?,
                &std::fs::read(source.join("package-lock.json"))?,
            )?;
            server_files.sort_by(|a, b| a.0.cmp(&b.0));
        }
    }
    if let Some(native) = &native {
        files.retain(|(name, _)| !name.starts_with("infuser-native/"));
        walk(native.path(), native.path(), &mut files)?;
    }
    // Godot packages resources inside a PCK. Attach only this conventional
    // delivery image separately; never upload the art master or provenance files.
    let hero = project.join(crate::card_art::PATH);
    if !files.iter().any(|(name, _)| name == crate::card_art::PATH) && hero.exists() {
        ensure!(
            !project
                .join("infuser-art")
                .symlink_metadata()?
                .file_type()
                .is_symlink()
                && hero.symlink_metadata()?.file_type().is_file(),
            "card hero must be a regular project file"
        );
        files.push((crate::card_art::PATH.into(), hero));
    }
    if let Some((_, path)) = files.iter().find(|(name, _)| name == crate::card_art::PATH) {
        ensure!(
            path.metadata()?.len() <= crate::card_art::MAX_BYTES as u64,
            "card hero exceeds 250 KiB"
        );
        crate::card_art::validate(&std::fs::read(path)?)?;
        ensure!(
            capabilities["card_art"]["path"] == crate::card_art::PATH,
            "this Infuser server needs an update before it can accept card artwork"
        );
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let max_files = capabilities["max_files"]
        .as_u64()
        .unwrap_or(limits::FILE_COUNT as u64);
    ensure!(
        files.len() as u64 <= max_files,
        "too many exported files (max_files: {max_files}). Nothing was uploaded."
    );
    // Use the limits this server already advertised. A higher operator limit
    // must be accepted; a lower one fails here, naming the file, before upload.
    let max_file = capabilities["max_file_bytes"]
        .as_u64()
        .unwrap_or(limits::FILE_BYTES);
    let max_build = capabilities["max_build_bytes"]
        .as_u64()
        .unwrap_or(limits::BUILD_BYTES);
    let mut total = 0u64;
    let mut largest: Option<(String, u64)> = None;
    for (name, path) in &files {
        let size = path.metadata()?.len();
        ensure!(
            size <= max_file,
            "{name} is {size} bytes, over this server's per-file limit of {max_file} bytes (max_file_bytes). Nothing was uploaded."
        );
        let bigger = match &largest {
            None => true,
            Some((_, biggest)) => size > *biggest,
        };
        if bigger {
            largest = Some((name.clone(), size));
        }
        total = total.saturating_add(size);
    }
    ensure!(
        total <= max_build,
        "this export is {total} bytes, over this server's build limit of {max_build} bytes (max_build_bytes). Largest file: {}. Nothing was uploaded.",
        largest
            .as_ref()
            .map(|(name, _)| name.as_str())
            .unwrap_or("none")
    );
    if let Some(active) = capabilities["sdk_contract"]["active_target"].as_u64() {
        ensure!(
            parsed
                .sdk
                .as_ref()
                .and_then(|sdk| sdk.target)
                .is_some_and(|target| u64::from(target) >= active),
            "The active game targets SDK level {active}. Restore sdk.target in infuser.game.json before publishing. Nothing was uploaded."
        );
    }
    if parsed.sdk.as_ref().and_then(|sdk| sdk.target).is_none()
        && crate::sdk_contract::target_scope(&parsed, files.iter().map(|(name, _)| name.as_str()))
            .required_by_host(&capabilities["sdk_contract"])
    {
        anyhow::bail!(
            "{} Nothing was uploaded.",
            crate::sdk_contract::TARGET_REQUIRED
        );
    }
    let checked = match (&inventory, &server_source) {
        (Some(bundle), Some(source)) => bundle.public_hashes(source, &files)?,
        _ => BTreeMap::new(),
    };
    let build = format!("b-{}-{}", crate::controller::now(), &secret()[..8]);
    let build_url = format!(
        "{api}/api/publisher/apps/{}/builds/{build}",
        connection.app_id
    );
    let isolated = isolated_export(&settings, engine, files.iter().map(|(n, _)| n.as_str()));
    let mut body = json!({"manifest":manifest,"server":server,"spa":settings["spa"].as_bool().unwrap_or(engine=="vite"),"cross_origin_isolation":isolated});
    if let Some(recipe) = &recipe {
        body["server_recipe"] = serde_json::to_value(recipe)?;
    }
    response(
        http.put(&build_url)
            .bearer_auth(&connection.token)
            .json(&body)
            .send_to_infuser()
            .await?,
    )
    .await?;
    let plan = if capabilities["file_reuse"]["version"] == 1 {
        let plan = plan_uploads(&http, &connection.token, &build_url, &files, &checked).await?;
        files.retain(|(name, _)| plan.uploads.contains_key(name));
        plan
    } else {
        println!(
            "Uploading {} files ({:.1} MiB)…",
            files.len(),
            total as f64 / 1048576.
        );
        UploadPlan::default()
    };
    for (name, path) in files {
        let bytes = std::fs::read(path)?;
        if let Some(digest) = plan.uploads.get(&name).or_else(|| checked.get(&name)) {
            ensure!(
                artifact::sha256(bytes.as_slice())? == *digest,
                "{name} changed during publication. Finish exporting and publish again."
            );
        }
        let mut url = reqwest::Url::parse(&format!("{build_url}/files/"))?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid upload URL"))?
            .pop_if_empty()
            .extend(name.split('/'));
        response(
            http.put(url)
                .bearer_auth(&connection.token)
                .timeout(upload_timeout(bytes.len() as u64))
                .header("content-type", "application/octet-stream")
                .body(bytes)
                .send_to_infuser()
                .await?,
        )
        .await
        .with_context(|| format!("upload {name}"))?;
    }
    if let Some(recipe) = &recipe {
        println!("Uploading {} server source files…", server_files.len());
        for (name, path) in server_files {
            let mut url = reqwest::Url::parse(&format!("{build_url}/server/files/"))?;
            url.path_segments_mut()
                .map_err(|_| anyhow::anyhow!("invalid server upload URL"))?
                .pop_if_empty()
                .extend(name.split('/'));
            let bytes = if let Some(bundle) = &inventory {
                bundle.read_upload(&path, &name)?
            } else {
                std::fs::read(path)?
            };
            response(
                http.put(url)
                    .bearer_auth(&connection.token)
                    .timeout(upload_timeout(bytes.len() as u64))
                    .header("content-type", "application/octet-stream")
                    .body(bytes)
                    .send_to_infuser()
                    .await?,
            )
            .await
            .with_context(|| format!("upload server/{name}"))?;
        }
        if let (Some(bundle), Some(source)) = (&inventory, &server_source) {
            bundle.verify(source, recipe)?;
        }
        let job_url = format!("{build_url}/server-build");
        let mut job = response(
            http.post(&job_url)
                .bearer_auth(&connection.token)
                .send_to_infuser()
                .await?,
        )
        .await?;
        println!("Server packaging queued. Build: {build}");
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(PACKAGING_WAIT_SECONDS);
        let mut last_state = String::new();
        loop {
            if let Some(reason) = job["blocked"].as_str() {
                anyhow::bail!(
                    "Server packaging paused for {build}. {reason} The current game is unchanged."
                );
            }
            let state = job["state"]
                .as_str()
                .context("server-build response missing state")?;
            if state != last_state {
                println!("Server: {state}");
                last_state = state.to_owned();
            }
            if state == "ready" {
                break;
            }
            ensure!(
                state != "failed",
                "server packaging failed for {build}: {}\n{}",
                job["error"].as_str().unwrap_or("unknown error"),
                job["logs"].as_str().unwrap_or("")
            );
            ensure!(
                tokio::time::Instant::now() < deadline,
                "server packaging is still pending; inspect {job_url} with the same credentials, then publish this build when ready. The current game is unchanged."
            );
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            job = response(
                http.get(&job_url)
                    .bearer_auth(&connection.token)
                    .send_to_infuser()
                    .await?,
            )
            .await?;
        }
    }
    ensure!(
        !(has(args, "--beta") && has(args, "--preview")),
        "--beta keeps the game for the uploading member; --preview hides it for admins. Use only one."
    );
    let mut publication = json!({"listed":!has(args,"--preview"),"allow_duplicate_title":has(args,"--allow-duplicate-title")});
    if has(args, "--beta") {
        publication["beta"] = json!(true);
    }
    // Reused files skipped the PUT check. Check again after any server packaging
    // without rereading large exports just before publication.
    for (path, size, modified) in plan.reused {
        let current = path.symlink_metadata();
        ensure!(
            current.is_ok_and(|m| m.is_file()
                && m.len() == size
                && m.modified().ok() == Some(modified)),
            "{} changed during publication. Finish exporting and publish again.",
            path.display()
        );
    }
    if let Some(sdk) = parsed.sdk.as_ref().filter(|sdk| sdk.target.is_some()) {
        let status = response(
            http.get(&build_url)
                .bearer_auth(&connection.token)
                .send_to_infuser()
                .await?,
        )
        .await?;
        ensure!(
            sdk.receipt()
                .as_object()
                .unwrap()
                .iter()
                .all(|(key, value)| status["sdk_contract"].get(key) == Some(value)),
            "the host stored a different SDK declaration for {build}. Stopping before promotion."
        );
    }
    let promotion = response(
        http.post(format!("{build_url}/publish"))
            .bearer_auth(&connection.token)
            .json(&publication)
            .send_to_infuser()
            .await?,
    )
    .await?;
    drop(godot_export);
    let modes = play_modes_label(&parsed.play_modes);
    if promotion["state"] == "queued" {
        println!(
            "Uploaded {title} ({build}). Play modes: {modes}. Update queued; it will activate automatically after the shared session ends and its server sleeps."
        );
    } else if promotion["state"] == "beta" {
        println!(
            "Uploaded {title} ({build}). Play modes: {modes}. Unpublished beta: only you can see and play it. To promote this exact build, POST {{}} to /api/publisher/apps/{}/builds/{build}/publish (docs/publishing-http.md). A fresh CLI publish creates another build.",
            connection.app_id
        );
    } else {
        println!(
            "Published {title} ({build}). Play modes: {modes}. {}",
            if has(args, "--preview") {
                "Admin-only preview: hidden from players."
            } else {
                "Ready in the Library."
            }
        );
    }
    print_publish_warnings(&promotion, warned_drop);
    if let Some(url) = promotion["url"].as_str() {
        println!("Game link: {url}");
    }
    Ok(())
}

/// Read a three-hour opaque setup code from stdin; write the durable credential privately.
pub async fn connect(args: &[String]) -> Result<()> {
    use std::io::Read;
    let mut code = String::new();
    std::io::stdin().take(16384).read_to_string(&mut code)?;
    let token = code
        .trim()
        .strip_prefix("infuser_setup_")
        .context("expected the setup code from the Infuser prompt on stdin")?;
    ensure!(
        token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid setup code"
    );
    let app = option(args, "--app").context("--app APP_ID is required")?;
    ensure!(crate::config::slug(&app), "invalid app ID");
    let api_url = option(args, "--server").context("--server HTTPS_ORIGIN is required")?;
    let api_url = api_url.trim_end_matches('/');
    let url = reqwest::Url::parse(api_url)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "setup requires an HTTPS API origin"
    );
    let output = PathBuf::from(
        option(args, "--output").unwrap_or_else(|| format!(".local/{app}.credentials.json")),
    );
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    // Reserve the destination before consuming the one-time token. Never overwrite
    // an existing working connection file just because another prompt was pasted.
    let file = crate::private_file::reserve(&output).context(
        "cannot create credential file; choose a new path or reuse the existing connection",
    )?;
    let http = http_client(args, 30)?;
    let connection = response(
        http.post(format!("{}/api/publisher/claim", api_url))
            .json(&json!({"token":token,"app_id":app}))
            .send_to_infuser()
            .await?,
    )
    .await?;
    ensure!(
        connection["app_id"] == app
            && connection["api_url"] == api_url
            && connection["token"].as_str().is_some_and(|t| t.len() >= 32),
        "server returned an unexpected connection"
    );
    crate::private_file::finish_json(file, &connection)?;
    println!(
        "Game connected. Credentials saved to {}. Keep this file out of Git and game exports.",
        output.display()
    );
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn publishing_retries_admission_busy_and_preserves_structured_errors() -> Result<()> {
    use axum::{Router, response::IntoResponse, routing::put};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/", listener.local_addr()?);
    let app=Router::new().route("/",put(move |body:String| {let counter=counter.clone();async move {
        assert_eq!(body,"same upload");
        if counter.fetch_add(1,Ordering::Relaxed)==0 {
            (axum::http::StatusCode::SERVICE_UNAVAILABLE,[("retry-after","0")],"busy").into_response()
        } else {
            (axum::http::StatusCode::UNPROCESSABLE_ENTITY,axum::Json(json!({"error":{"code":"fixture_rejected","message":"Missing game entry file"}}))).into_response()
        }
    }}));
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let result = response(
        reqwest::Client::new()
            .put(url)
            .body("same upload")
            .send_to_infuser()
            .await?,
    )
    .await;
    server.abort();
    let message = result.unwrap_err().to_string();
    assert!(
        message.contains("422")
            && message.contains("fixture_rejected")
            && message.contains("Missing game entry file")
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    Ok(())
}
