use super::*;

pub(super) const INPUT_METHODS: &[&str] =
    &["keyboard", "mouse", "keyboard_mouse", "touch", "gamepad"];
pub(super) const ENGINES: &[&str] = &["bevy", "godot", "unity", "threejs", "html", "other"];
pub(super) const AUTHOR_MODEL_MAX_CHARS: usize = 120;
pub(super) const AUTHOR_MODELS_MAX: usize = 10;

fn valid_author_model(model: &str) -> bool {
    !model.is_empty()
        && model.chars().count() <= AUTHOR_MODEL_MAX_CHARS
        && !model.chars().any(char::is_control)
}

pub(super) fn title<'a>(data: &'a platform::Data, app: &str, fallback: &'a str) -> &'a str {
    data.metadata
        .get(app)
        .and_then(|m| m.title.as_deref())
        .unwrap_or(fallback)
}

pub(super) fn art_pending(data: &platform::Data, app: &str) -> bool {
    data.metadata.get(app).is_some_and(|metadata| {
        metadata
            .art_prompt
            .as_deref()
            .is_some_and(|prompt| Some(hash(prompt)) != metadata.art_prompt_completed_revision)
    })
}

fn view(d: &platform::Data, app: &str, root: &std::path::Path) -> Result<Value> {
    let active = d.apps.get(app).ok_or_else(|| fault(404, "unknown game"))?;
    let build = &d.builds[&build_key(app, &active.build)];
    let metadata = d.metadata.get(app).cloned().unwrap_or_default();
    let prompt_revision = metadata.art_prompt.as_deref().map(hash);
    let prompt_pending = art_pending(d, app);
    Ok(
        json!({"app_id":app,"private_group":d.groups.app(app),"build":active.build,"listed":active.listed,
        "title":title(d,app,&build.manifest.title),"title_override":metadata.title,"title_locked":metadata.title_locked,"orientation":build.manifest.orientation,
        "description":metadata.description,"input_methods":metadata.input_methods,
        "author_models":metadata.author_models,"author_model":metadata.author_model,"engine":metadata.engine,
        "effort_level":metadata.effort_level,"estimated_prompts":metadata.estimated_prompts,
        "art_prompt":metadata.art_prompt,"art_prompt_revision":prompt_revision,"art_prompt_pending":prompt_pending,
        "card_art_url":card_art::url(app,&active.build,build,d.metadata.get(app),root),
        "card_art_override":metadata.card_art_revision,"updated":metadata.updated,
        "tags":d.tags.get(app).cloned().unwrap_or_default(),
        "slug":d.game_urls.get(app).map(|u|&u.slug)}),
    )
}

pub(super) fn authorize(p: &Platform, h: &HeaderMap, app: &str) -> Result<()> {
    if p.publisher(h, Some("all-games"), "metadata").is_ok() {
        return Ok(());
    }
    let group = p.db.read()?.groups.app(app).to_owned();
    if p.publisher(h, Some(&group), "metadata-group").is_ok() {
        return Ok(());
    }
    p.publisher(h, Some(app), "publish")?;
    Ok(())
}

pub(super) async fn list_metadata(State(p): State<Platform>, h: HeaderMap) -> Answer {
    let group = if p.publisher(&h, Some("all-games"), "metadata").is_ok() {
        None
    } else {
        Some(p.publisher(&h, None, "metadata-group")?)
    };
    let data = p.db.read()?;
    let apps = data
        .apps
        .keys()
        .filter(|app| {
            group
                .as_ref()
                .is_none_or(|group| data.groups.app(app) == group)
        })
        .map(|app| view(&data, app, &p.root()))
        .collect::<Result<Vec<_>>>()?;
    Ok(reply(
        json!({"version":1,"apps":apps,"description_max_chars":2000,
        "art_prompt_max_chars":4000,"author_model_max_chars":AUTHOR_MODEL_MAX_CHARS,
        "author_models":{"max_items":AUTHOR_MODELS_MAX,"max_chars":AUTHOR_MODEL_MAX_CHARS},
        "engines":ENGINES,"effort_level_max_chars":40,"estimated_prompts_max":1_000_000,"card_art":crate::card_art::capabilities()}),
    ))
}

pub(super) async fn get_metadata(
    State(p): State<Platform>,
    Path(app): Path<String>,
    h: HeaderMap,
) -> Answer {
    authorize(&p, &h, &app)?;
    Ok(reply(view(&p.db.read()?, &app, &p.root())?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Patch {
    #[serde(default, deserialize_with = "present_text")]
    title: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_text")]
    description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_text")]
    art_prompt: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_text")]
    author_model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_methods")]
    author_models: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present_text")]
    engine: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_text")]
    effort_level: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_u32")]
    estimated_prompts: Option<Option<u32>>,
    #[serde(default, deserialize_with = "present_methods")]
    input_methods: Option<Vec<String>>,
}
fn present_methods<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Vec<String>>, D::Error> {
    Ok(Some(
        Option::<Vec<String>>::deserialize(d)?.unwrap_or_default(),
    ))
}
fn present_text<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}
fn present_u32<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<u32>>, D::Error> {
    Ok(Some(Option::<u32>::deserialize(d)?))
}
pub(super) async fn patch_metadata(
    State(p): State<Platform>,
    Path(app): Path<String>,
    h: HeaderMap,
    Json(body): Json<Patch>,
) -> Answer {
    authorize(&p, &h, &app)?;
    ensure!(
        body.title.is_some()
            || body.description.is_some()
            || body.art_prompt.is_some()
            || body.author_model.is_some()
            || body.author_models.is_some()
            || body.engine.is_some()
            || body.effort_level.is_some()
            || body.estimated_prompts.is_some()
            || body.input_methods.is_some(),
        fault(
            400,
            "provide title, description, art_prompt, author_model, author_models, engine, effort_level, estimated_prompts, or input_methods; null clears that field"
        )
    );
    ensure!(
        body.author_model.is_none() || body.author_models.is_none(),
        fault(400, "send author_model or author_models, not both")
    );
    if let Some(methods) = &body.input_methods {
        ensure!(
            methods.len() <= INPUT_METHODS.len()
                && methods
                    .iter()
                    .enumerate()
                    .all(|(index, method)| INPUT_METHODS.contains(&method.as_str())
                        && !methods[..index].contains(method)),
            fault(
                422,
                "input_methods must contain distinct supported input methods"
            )
        );
    }
    let title = body.title.as_ref().map(|v| v.as_deref().map(str::trim));
    let description = body
        .description
        .as_ref()
        .map(|v| v.as_deref().map(str::trim));
    let art_prompt = body
        .art_prompt
        .as_ref()
        .map(|v| v.as_deref().map(str::trim));
    let author_model = body
        .author_model
        .as_ref()
        .map(|v| v.as_deref().map(str::trim));
    let author_models = body.author_models.as_ref().map(|models| {
        models
            .iter()
            .map(|model| model.trim().to_owned())
            .collect::<Vec<_>>()
    });
    let engine = body.engine.as_ref().map(|value| value.as_deref());
    let effort_level = body
        .effort_level
        .as_ref()
        .map(|v| v.as_deref().map(str::trim));
    let estimated_prompts = body.estimated_prompts;
    if let Some(Some(title)) = title {
        ensure!(
            !title.is_empty()
                && title.chars().count() <= 80
                && !title.chars().any(char::is_control),
            fault(
                422,
                "title must be 1–80 characters without control characters"
            )
        );
    }
    if let Some(Some(description)) = description {
        ensure!(
            !description.is_empty()
                && description.chars().count() <= 2000
                && !description.chars().any(char::is_control),
            fault(
                422,
                "description must be 1–2000 characters without control characters"
            )
        );
    }
    if let Some(Some(prompt)) = art_prompt {
        ensure!(
            !prompt.is_empty()
                && prompt.chars().count() <= 4000
                && !prompt.chars().any(|c| c.is_control() && c != '\n'),
            fault(
                422,
                "art_prompt must be 1–4000 characters; newlines are allowed"
            )
        );
    }
    if let Some(Some(model)) = author_model {
        ensure!(
            valid_author_model(model),
            fault(
                422,
                "author_model must be 1–120 characters without control characters"
            )
        );
    }
    if let Some(models) = &author_models {
        ensure!(
            models.len() <= AUTHOR_MODELS_MAX
                && models.iter().all(|model| valid_author_model(model))
                && models
                    .iter()
                    .enumerate()
                    .all(|(index, model)| !models[..index].contains(model)),
            fault(
                422,
                "author_models must contain at most 10 distinct models of 1–120 characters without control characters"
            )
        );
    }
    if let Some(Some(engine)) = engine {
        ensure!(
            ENGINES.contains(&engine),
            fault(
                422,
                "engine must be bevy, godot, unity, threejs, html, or other"
            )
        );
    }
    if let Some(Some(effort)) = effort_level {
        ensure!(
            !effort.is_empty()
                && effort.chars().count() <= 40
                && !effort.chars().any(char::is_control),
            fault(
                422,
                "effort_level must be 1–40 characters without control characters"
            )
        );
    }
    if let Some(Some(prompts)) = estimated_prompts {
        ensure!(
            (1..=1_000_000).contains(&prompts),
            fault(
                422,
                "estimated_prompts must be an integer from 1 to 1000000"
            )
        );
    }
    p.db.metadata_update(
        &app,
        platform::MetadataUpdate {
            title,
            description,
            art_prompt,
            author_model,
            author_models: author_models.as_deref(),
            engine,
            effort_level,
            estimated_prompts,
            input_methods: body.input_methods.as_deref(),
            ..Default::default()
        },
    )?;
    Ok(reply(view(&p.db.read()?, &app, &p.root())?))
}

pub(super) async fn put_art(
    State(p): State<Platform>,
    Path(app): Path<String>,
    h: HeaderMap,
    body: Bytes,
) -> Answer {
    authorize(&p, &h, &app)?;
    crate::card_art::validate(&body).map_err(|e| fault(422, &format!("{e:#}")))?;
    let _guard = p.publishing.lock().unwrap();
    let d = p.db.read()?;
    ensure!(d.apps.contains_key(&app), fault(404, "unknown game"));
    let prior = d.metadata.get(&app).map_or(0, |m| m.card_art_bytes);
    let total = super::server_builds::content_bytes(&d);
    let size = body.len() as u64;
    ensure!(
        total - prior + size <= p.config().controller.content_budget_mb * 1024 * 1024,
        fault(507, "installation content budget is full")
    );
    p.ensure_publish_disk_for(size.saturating_mul(2))?;
    let complete_prompt = h
        .get("x-infuser-art-prompt-revision")
        .map(|v| {
            v.to_str()
                .map_err(|_| fault(400, "invalid art prompt revision"))
        })
        .transpose()?;
    p.db.metadata_update(
        &app,
        platform::MetadataUpdate {
            art: Some(Some(&body)),
            complete_prompt,
            ..Default::default()
        },
    )?;
    Ok(reply(view(&p.db.read()?, &app, &p.root())?))
}

pub(super) async fn delete_art(
    State(p): State<Platform>,
    Path(app): Path<String>,
    h: HeaderMap,
) -> Answer {
    authorize(&p, &h, &app)?;
    p.db.metadata_update(
        &app,
        platform::MetadataUpdate {
            art: Some(None),
            ..Default::default()
        },
    )?;
    Ok(reply(view(&p.db.read()?, &app, &p.root())?))
}
