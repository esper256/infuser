//! Offline authoring only. Each invocation owns a fresh platform, content tree,
//! synthetic members and loopback listener. Never open the installed controller.
use super::*;
use crate::{
    config::{Config, TargetRollout},
    controller::{Controller, now},
    manifest::{Manifest, Mode, SoloRuntime},
    platform::{self, App, Build, Launch},
    portal::{self, Platform},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use std::{
    collections::VecDeque,
    fs,
    sync::{Arc, Mutex},
};
use tokio::net::TcpListener;
use tower::ServiceExt;

mod container;
mod multiplayer;
mod native;
const APP: &str = "sandbox";
const DOMAIN: &str = "games.example.com";
const API: &str = "/_infuser/api/v1/";

struct Lab {
    platform: Platform,
    routes: Router,
    host: String,
    key: String,
    manifest: Manifest,
    web: bool,
    isolated: bool,
    native: Option<PathBuf>,
    launches: Mutex<BTreeMap<String, Arc<Session>>>,
    device: Mutex<BTreeMap<String, String>>,
    log: Mutex<VecDeque<Value>>,
}

struct Session {
    id: String,
    token: String,
    player: String,
    fault: Mutex<String>,
}

fn stage(
    project: &Path,
    settings: &Value,
    args: &[String],
    dest: &Path,
) -> Result<BTreeMap<String, u64>> {
    let default = if project_engine(project) == "vite" {
        VITE_EXPORT
    } else {
        "."
    };
    let dir = project.join(
        option(args, "--web-dir")
            .as_deref()
            .or(settings["web_dir"].as_str())
            .unwrap_or(default),
    );
    if has(args, "--godot") && !dir.join("index.html").is_file() && !has(args, "--web-dir") {
        return Ok(Default::default());
    }
    ensure!(
        dir.join("index.html").is_file(),
        "Build the Web export first and set web_dir or --web-dir to its directory. For native Godot source use --godot."
    );
    let dir = dir.canonicalize()?;
    let mut files = Vec::new();
    walk(&dir, &dir, &mut files)?;
    for key in [
        &settings["server"]["dir"],
        &settings["native_linux"],
        &settings["native_windows"],
    ] {
        if let Some(value) = key.as_str()
            && let Ok(path) = project.join(value).canonicalize()
        {
            ensure!(
                !(dir.starts_with(&path)
                    || has(args, "--executable-server") && path.starts_with(&dir)),
                "Keep the Web export separate from server and native files"
            );
            files.retain(|(_, file)| !file.starts_with(&path));
        }
    }
    ensure!(
        files.len() <= limits::FILE_COUNT && sdk::check_files(&files)? <= limits::BUILD_BYTES,
        "Web export exceeds the publishing budget"
    );
    files
        .into_iter()
        .map(|(name, file)| {
            ensure!(
                portal::valid_path(&name),
                "Unsupported Web export path: {name}"
            );
            let target = dest.join(&name);
            fs::create_dir_all(target.parent().unwrap())?;
            Ok((name, fs::copy(file, target)?))
        })
        .collect()
}

pub(super) async fn run(project: &Path, args: &[String]) -> Result<()> {
    ensure!(
        !has(args, "--credentials"),
        "Sandbox uses disposable players. Omit --credentials."
    );
    let mut options = args[2..].iter().skip(usize::from(
        args.get(2).is_some_and(|v| !v.starts_with('-')),
    ));
    while let Some(flag) = options.next() {
        match flag.as_str() {
            "--web-dir" | "--peerjs-port" | "--server-port" => ensure!(
                options.next().is_some_and(|v| !v.starts_with('-')),
                "Missing value for {flag}"
            ),
            "--executable-server"
            | "--node-server"
            | "--godot"
            | "--no-records"
            | "--solo"
            | "--offline" => {}
            _ => anyhow::bail!("Unknown sandbox option {flag}. See infuser sdk sandbox --help"),
        }
    }
    let project = project.canonicalize()?;
    let settings: Value = serde_json::from_slice(
        &fs::read(project.join(AUTHORING_MANIFEST)).context("Missing infuser.game.json")?,
    )?;
    let (_, manifest) = authoring_manifest(&settings, APP, args)?;
    let executable = has(args, "--executable-server");
    if executable {
        ensure!(
            !has(args, "--node-server")
                && !has(args, "--server-port")
                && !has(args, "--godot")
                && settings["server"]["runtime"] == "executable"
                && manifest.dedicated_sessions(),
            "Use --executable-server alone with an executable managed WebSocket game"
        );
    } else {
        ensure!(
            settings["server"]["runtime"] != "executable",
            "The declared server requires explicit --executable-server and INFUSER_EXECUTABLE_BASE"
        );
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let files = stage(
        &project,
        &settings,
        args,
        &root.join("content/sandbox/local"),
    )?;
    let web = !files.is_empty();
    let isolated = isolated_export(
        &settings,
        project_engine(&project),
        files.keys().map(String::as_str),
    );
    let native = if has(args, "--godot") {
        Some(native::prepare(&project, root)?)
    } else {
        None
    };
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let host = listener.local_addr()?.to_string();
    let mut cfg: Config = toml::from_str("[controller]")?;
    cfg.controller.state_dir = root.into();
    cfg.controller.domain = DOMAIN.into();
    cfg.controller.disk_reserve_mb = 64;
    cfg.controller.sdk_target_1 = TargetRollout::Accept;
    cfg.controller.sdk_records = !has(args, "--no-records");
    let image = if executable {
        Some(container::Image::prepare(&cfg, &project, &settings, &files).await?)
    } else {
        None
    };
    let result = async {
        let (p, _relay) = multiplayer::platform(
            cfg,
            &project,
            &settings,
            &manifest,
            args,
            &host,
            image.as_ref().map(|i| i.spec.clone()),
        )
        .await?;
        p.db.edit(|d| {
            d.builds.insert(
                "sandbox/local".into(),
                Build {
                    manifest: manifest.clone(),
                    server: p
                        .controller
                        .snapshot()
                        .games
                        .get(APP)
                        .map(|g| g.spec.clone()),
                    spa: settings["spa"] == true,
                    cross_origin_isolation: isolated,
                    ready: true,
                    created: now(),
                    files: files.into(),
                },
            );
            d.apps.insert(
                APP.into(),
                App {
                    publication: None,
                    build: "local".into(),
                    listed: true,
                    updated: now(),
                },
            );
            for (name, avatar) in [("river", "loot-raccoon"), ("sky", "ember-raven")] {
                d.members
                    .get_mut(&format!("{name}@example.com"))
                    .context("Missing sandbox player")?
                    .avatar = Some(avatar.into());
            }
            d.owners.insert(APP.into(), "river@example.com".into());
            Ok(())
        })?;
        let key = secret();
        let url = format!("http://{host}/#{key}");
        let lab = Arc::new(Lab {
            routes: portal::router(p.clone()),
            platform: p.clone(),
            host,
            key,
            manifest,
            web,
            isolated,
            native,
            launches: Mutex::default(),
            device: Default::default(),
            log: Mutex::default(),
        });
        let router = Router::new().fallback(dispatch).with_state(lab);
        if let Some(image) = image.as_ref() {
            return image.serve(p, listener, router, &url).await;
        }
        println!("{}", json!({"url":url}));
        eprintln!("Open the URL above. Ctrl+C stops the sandbox and discards test data.");
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?;
        Ok(())
    }
    .await;
    if let Some(image) = image {
        image.cleanup().await?;
    }
    result
}

impl Lab {
    fn launch(&self, player: &str, fault: &str) -> Result<Arc<Session>> {
        ensure!(
            matches!(player, "river" | "sky" | "guest"),
            "Choose river, sky or guest"
        );
        let guest = player == "guest";
        let id = secret()[..32].to_string();
        let token = secret();
        let lease = if self.manifest.server_start.is_none()
            && self.platform.controller.snapshot().games.contains_key(APP)
        {
            Some(self.platform.controller.acquire(APP, &id, now())?)
        } else {
            None
        };
        self.platform.db.insert_launch(
            &id,
            &Launch {
                guest_number: None,
                deployment: None,
                visit: None,
                intent: None,
                app: APP.into(),
                build: "local".into(),
                email: if player == "sky" {
                    "sky@example.com"
                } else {
                    "river@example.com"
                }
                .into(),
                guest,
                host: format!("g-{id}.{DOMAIN}"),
                token_hash: platform::hash(&token),
                exchanged: true,
                expires: now() + 3600,
                ended: false,
                end_reason: None,
                library_session: String::new(),
                grant_expires: 0,
                seen: now(),
                lease_id: lease
                    .as_ref()
                    .and_then(|l| l["lease_id"].as_str())
                    .map(str::to_owned),
                lease_token: lease
                    .as_ref()
                    .and_then(|l| l["lease_token"].as_str())
                    .map(str::to_owned),
                beta: false,
            },
        )?;
        let session = Arc::new(Session {
            id: id.clone(),
            token,
            player: player.into(),
            fault: Mutex::new(fault.into()),
        });
        self.launches.lock().unwrap().insert(id, session.clone());
        Ok(session)
    }

    async fn control(&self, input: Value) -> Result<Value> {
        let action = input["action"].as_str().unwrap_or("state");
        let fault = input["fault"].as_str().unwrap_or("none");
        ensure!(
            matches!(fault, "none" | "startup" | "load" | "write" | "lost"),
            "Unknown fault"
        );
        match action {
            "state" => {
                let sessions: Vec<_> = self
                    .launches
                    .lock()
                    .unwrap()
                    .values()
                    .map(|s| json!({"id":s.id,"player":s.player,"fault":*s.fault.lock().unwrap()}))
                    .collect();
                Ok(
                    json!({"manifest":self.manifest,"web":self.web,"godot":self.native.is_some(),"sessions":sessions,"events":*self.log.lock().unwrap()}),
                )
            }
            "launch" => {
                let native = input["godot"] == true;
                ensure!(
                    if native {
                        self.native.is_some()
                    } else {
                        self.web
                    },
                    "Missing export. Use --godot for native Godot."
                );
                let s = self.launch(input["player"].as_str().unwrap_or("river"), fault)?;
                if native {
                    return native::launch(self.native.as_ref().unwrap(), &self.host, &s);
                }
                Ok(
                    json!({"id":s.id,"url":format!("http://g-{}.localhost:{}/__play",s.id,self.host.split_once(':').unwrap().1)}),
                )
            }
            "fault" | "save" | "read" => {
                let s = self
                    .launches
                    .lock()
                    .unwrap()
                    .get(input["id"].as_str().unwrap_or(""))
                    .cloned()
                    .context("Choose a launch")?;
                if action == "fault" {
                    *s.fault.lock().unwrap() = fault.into();
                    return Ok(json!({"fault":fault}));
                }
                let group = input["group"].as_str();
                let name = group
                    .or(input["slot"].as_str())
                    .context("Provide a slot or group")?;
                ensure!(crate::config::slug(name), "Invalid slot or group");
                let path = if group.is_some() {
                    format!("{API}cloud/v1/groups/{name}")
                } else {
                    format!("{API}saves/{name}")
                };
                let read = self.save_call(&s, &path, "GET", Value::Null).await?;
                if action == "read" {
                    return Ok(read);
                }
                let data = input.get("data").context("Provide data")?;
                if group.is_some() {
                    self.save_call(&s,&path,"POST",json!({"expected_revision":read["revision"],"commit_id":secret()[..32],"files":data,"summary":"Sandbox edit"})).await
                } else {
                    self.save_call(
                        &s,
                        &path,
                        "PUT",
                        json!({"version":read["version"],"data":data}),
                    )
                    .await
                }
            }
            _ => anyhow::bail!("Unknown action"),
        }
    }

    async fn save_call(&self, s: &Session, path: &str, method: &str, data: Value) -> Result<Value> {
        let mut req = axum::http::Request::builder()
            .uri(path)
            .method(method)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(data.to_string()))?;
        s.authorize(&mut req);
        let response = self.routes.clone().oneshot(req).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024).await?;
        ensure!(
            status.is_success(),
            "Save API {status} {}",
            String::from_utf8_lossy(&bytes)
        );
        Ok(serde_json::from_slice(&bytes)?)
    }
}

impl Session {
    fn authorize(&self, req: &mut Request) {
        let host = format!("g-{}.{DOMAIN}", self.id);
        let headers = req.headers_mut();
        headers.remove(header::COOKIE);
        headers.insert(header::HOST, host.parse().unwrap());
        headers.insert(header::ORIGIN, format!("https://{host}").parse().unwrap());
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", self.token).parse().unwrap(),
        );
    }
}

async fn dispatch(State(lab): State<Arc<Lab>>, req: Request) -> Response {
    let isolated = lab.isolated
        || req
            .headers()
            .get(header::HOST)
            .is_some_and(|v| v == lab.host.as_str());
    let mut response = serve(&lab, req).await.unwrap_or_else(|err| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":err.to_string()})),
        )
            .into_response()
    });
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
    if isolated {
        h.insert("cross-origin-opener-policy", "same-origin".parse().unwrap());
        h.insert(
            "cross-origin-embedder-policy",
            "require-corp".parse().unwrap(),
        );
    }
    h.insert(
        "cross-origin-resource-policy",
        "same-origin".parse().unwrap(),
    );
    h.insert("content-security-policy","default-src 'self' blob: data:; script-src 'self' 'unsafe-inline' 'unsafe-eval' blob:; style-src 'self' 'unsafe-inline'; connect-src 'self' blob: data:; frame-ancestors 'self'; base-uri 'self'; form-action 'none'; object-src 'none'".parse().unwrap());
    response
}

async fn serve(lab: &Lab, mut req: Request) -> Result<Response> {
    let h = req.headers();
    let host = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .context("Missing host")?;
    ensure!(
        h.get(header::ORIGIN)
            .is_none_or(|v| v == format!("http://{host}").as_str())
            && h.get("sec-fetch-site")
                .is_none_or(|v| v == "same-origin" || v == "none" || req.uri().path() == "/__play"),
        "Cross-origin request"
    );
    let path = req.uri().path().to_string();
    let s = if host == lab.host {
        if path == "/" {
            return Ok(Html(include_str!("../../sdk/sandbox/index.html")).into_response());
        }
        if path == "/control" {
            ensure!(
                req.method() == "POST" && h.get("x-sandbox").is_some_and(|k| k == lab.key.as_str()),
                "Open the URL printed by infuser sdk sandbox"
            );
            let bytes = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024).await?;
            return Ok(Json(lab.control(serde_json::from_slice(&bytes)?).await?).into_response());
        }
        if path.starts_with("/api/server/v1/") && !h.contains_key(header::ORIGIN) {
            req.headers_mut().insert(header::HOST, DOMAIN.parse()?);
            return Ok(lab.routes.clone().oneshot(req).await.unwrap());
        }
        let bearer = h
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .context("Missing native launch")?;
        lab.launches
            .lock()
            .unwrap()
            .values()
            .find(|s| s.token == bearer)
            .cloned()
    } else {
        let port = lab.host.split_once(':').unwrap().1;
        let id = host
            .strip_prefix("g-")
            .and_then(|h| h.strip_suffix(&format!(".localhost:{port}")))
            .context("Unknown sandbox host")?;
        lab.launches.lock().unwrap().get(id).cloned()
    }
    .context("Unknown sandbox launch")?;
    if path == "/__device" {
        let profile = if s.player == "guest" {
            &s.id
        } else {
            &s.player
        };
        ensure!(h.get("x-device").is_some(), "Expected player request");
        if req.method() == "PUT" {
            let bytes = axum::body::to_bytes(req.into_body(), 128 * 1024).await?;
            lab.device
                .lock()
                .unwrap()
                .insert(profile.clone(), String::from_utf8(bytes.to_vec())?);
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        return Ok(Json(lab.device.lock().unwrap().get(profile).cloned()).into_response());
    }
    if path == "/__play" {
        return Ok(Html(
            include_str!("../../sdk/sandbox/player.html")
                .replace(
                    "/*hd*/true",
                    if matches!(lab.manifest.resolution, crate::manifest::Resolution::Hd) {
                        "true"
                    } else {
                        "false"
                    },
                )
                .replace(
                    "/*managed*/false",
                    if matches!(
                        lab.manifest.resolution,
                        crate::manifest::Resolution::GameManaged
                    ) {
                        "true"
                    } else {
                        "false"
                    },
                ),
        )
        .into_response());
    }
    let origin = format!("http://{host}");
    s.authorize(&mut req);
    if path.starts_with("/_infuser/server/") {
        return multiplayer::proxy(lab, req).await;
    }
    if !path.starts_with("/_infuser/") {
        ensure!(
            matches!(req.method().as_str(), "GET" | "HEAD"),
            "Read-only export"
        );
        return Ok(portal::game_file(State(lab.platform.clone()), req)
            .await
            .into_response());
    }
    if path == "/_infuser/sdk/v1/sessions.js" {
        // The production transport uses TLS. This listener is loopback HTTP.
        return Ok((
            [(header::CONTENT_TYPE, "text/javascript")],
            include_str!("../../sdk/v1/sessions.js")
                .replace("url.protocol='wss:'", "url.protocol='ws:'"),
        )
            .into_response());
    }
    if path.ends_with(".js") {
        return Ok(lab.routes.clone().oneshot(req).await.unwrap());
    }
    let endpoint = path
        .strip_prefix(API)
        .unwrap_or_else(|| path.trim_start_matches("/_infuser/"));
    let method = req.method().to_string();
    let save = endpoint.starts_with("saves/") || endpoint.starts_with("cloud/v1/groups/");
    let fault = s.fault.lock().unwrap().clone();
    let write = save && matches!(method.as_str(), "PUT" | "POST");
    let unavailable = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"Sandbox service unavailable"})),
        )
            .into_response()
    };
    let mut response = if (fault == "startup" && endpoint == "context")
        || (fault == "load" && save && method == "GET")
        || (fault == "write" && write)
    {
        unavailable()
    } else {
        lab.routes.clone().oneshot(req).await.unwrap()
    };
    // A runtime endpoint returned by the real handler names its virtual HTTPS
    // host. Keep games following that URL inside this local launch.
    if (endpoint == "context"
        || (lab.manifest.multiplayer.is_some()
            || matches!(lab.manifest.solo_runtime, Some(SoloRuntime::SharedServer)))
            && matches!(endpoint, "runtime/v1" | "heartbeat"))
        && response.status().is_success()
    {
        let (mut parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, 2 * 1024 * 1024).await?;
        let mut value: Value = serde_json::from_slice(&bytes)?;
        for field in ["/endpoint/url", "/runtime/endpoint/url"] {
            if let Some(url) = value.pointer_mut(field) {
                *url = json!(format!("{origin}/_infuser/server"));
            }
        }
        if endpoint == "context" {
            value["library_url"] = json!(format!("http://{}/", lab.host));
        }
        parts.headers.remove(header::CONTENT_LENGTH);
        response = Response::from_parts(parts, Body::from(serde_json::to_vec(&value)?));
    }
    let lost = fault == "lost" && write && response.status().is_success();
    if lost {
        response = unavailable();
    }
    if !(matches!(endpoint, "heartbeat" | "input")
        || (endpoint.starts_with("peers/") && method == "GET"))
    {
        let mut log = lab.log.lock().unwrap();
        if log.len() == 100 {
            log.pop_front();
        }
        log.push_back(json!({"time":now(),"id":s.id,"player":s.player,"method":method,"path":endpoint,"status":response.status().as_u16(),"lost":lost}));
    }
    Ok(response)
}
