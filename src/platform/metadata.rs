//! Mutable presentation metadata lives outside immutable builds and legacy catalog JSON.
//! One bounded artwork blob per app; replacement and its revision commit atomically.
use super::*;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct GameMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub art_prompt: Option<String>,
    pub art_prompt_completed_revision: Option<String>,
    pub card_art_revision: Option<String>,
    pub card_art_bytes: u64,
    pub updated: u64,
    /// An admin rename. Later publishes and publisher title edits keep this name.
    #[serde(default)]
    pub title_locked: bool,
    #[serde(default)]
    pub author_model: Option<String>,
    /// Models that built or updated the game. Empty when none are recorded.
    /// `author_model` is the first entry, kept for older readers.
    #[serde(default)]
    pub author_models: Vec<String>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub effort_level: Option<String>,
    #[serde(default)]
    pub estimated_prompts: Option<u32>,
    #[serde(default)]
    pub input_methods: Vec<String>,
    #[serde(default)]
    pub graphics_compatibility: Option<bool>,
}

pub(super) fn initialize(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS game_metadata (
        app TEXT PRIMARY KEY, title TEXT, card_art_revision TEXT, card_art BLOB,
        updated INTEGER NOT NULL DEFAULT 0
    );",
    )?;
    let columns = c
        .prepare("PRAGMA table_info(game_metadata)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for name in [
        "input_methods",
        "description",
        "art_prompt",
        "art_prompt_completed_revision",
        "author_model",
        "author_models",
        "engine",
        "effort_level",
    ] {
        if !columns.iter().any(|column| column == name) {
            c.execute(
                &format!("ALTER TABLE game_metadata ADD COLUMN {name} TEXT"),
                [],
            )?;
        }
    }
    if !columns.iter().any(|column| column == "title_locked") {
        c.execute(
            "ALTER TABLE game_metadata ADD COLUMN title_locked INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !columns.iter().any(|column| column == "estimated_prompts") {
        c.execute(
            "ALTER TABLE game_metadata ADD COLUMN estimated_prompts INTEGER",
            [],
        )?;
    }
    if !columns
        .iter()
        .any(|column| column == "graphics_compatibility")
    {
        c.execute(
            "ALTER TABLE game_metadata ADD COLUMN graphics_compatibility INTEGER",
            [],
        )?;
    }
    Ok(())
}

/// A null `author_models` column falls back to the legacy column. A non-empty
/// list with a null legacy column was cleared by an older binary. If both are
/// set and the first item differs, the legacy column wins as one model.
fn reconcile_models(
    stored: Option<String>,
    legacy: Option<String>,
) -> (Vec<String>, Option<String>) {
    let list = stored.and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok());
    let models = match (list, legacy) {
        (Some(models), None) if !models.is_empty() => Vec::new(),
        (Some(models), Some(mirror))
            if models.first().map(String::as_str) != Some(mirror.as_str()) =>
        {
            vec![mirror]
        }
        (Some(models), _) => models,
        (None, Some(mirror)) => vec![mirror],
        (None, None) => Vec::new(),
    };
    let author_model = models.first().cloned();
    (models, author_model)
}

pub(super) fn read(c: &Connection) -> Result<BTreeMap<String, GameMetadata>> {
    let mut statement = c.prepare("SELECT app,title,card_art_revision,COALESCE(length(card_art),0),updated,description,art_prompt,art_prompt_completed_revision,title_locked,author_model,effort_level,estimated_prompts,input_methods,author_models,engine,graphics_compatibility FROM game_metadata")?;
    let rows = statement.query_map([], |r| {
        let (author_models, author_model) = reconcile_models(r.get(13)?, r.get(9)?);
        Ok((
            r.get(0)?,
            GameMetadata {
                title: r.get(1)?,
                input_methods: r
                    .get::<_, Option<String>>(12)?
                    .map(|methods| methods.split(',').map(String::from).collect())
                    .unwrap_or_default(),
                description: r.get(5)?,
                art_prompt: r.get(6)?,
                art_prompt_completed_revision: r.get(7)?,
                card_art_revision: r.get(2)?,
                card_art_bytes: r.get(3)?,
                updated: r.get(4)?,
                title_locked: r.get::<_, i64>(8)? != 0,
                author_model,
                author_models,
                engine: r.get(14)?,
                graphics_compatibility: r.get(15)?,
                effort_level: r.get(10)?,
                estimated_prompts: r
                    .get::<_, Option<i64>>(11)?
                    .and_then(|v| u32::try_from(v).ok()),
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Default)]
pub struct MetadataUpdate<'a> {
    pub title: Option<Option<&'a str>>,
    pub description: Option<Option<&'a str>>,
    pub art_prompt: Option<Option<&'a str>>,
    pub author_model: Option<Option<&'a str>>,
    pub author_models: Option<&'a [String]>,
    pub engine: Option<Option<&'a str>>,
    pub effort_level: Option<Option<&'a str>>,
    pub estimated_prompts: Option<Option<u32>>,
    pub input_methods: Option<&'a [String]>,
    pub art: Option<Option<&'a [u8]>>,
    /// Completing artwork must not overwrite a newer brief or a completed request.
    pub complete_prompt: Option<&'a str>,
    /// Admin rename. Publisher title edits cannot set or clear the lock.
    pub override_lock: bool,
}

fn write_models(tx: &Transaction<'_>, app: &str, models: &[String]) -> Result<()> {
    let encoded = if models.is_empty() {
        None
    } else {
        Some(serde_json::to_string(models)?)
    };
    tx.execute(
        "UPDATE game_metadata SET author_models=?2,author_model=?3,updated=?4 WHERE app=?1",
        params![app, encoded, models.first().map(String::as_str), now()],
    )?;
    Ok(())
}

impl Database {
    pub fn metadata_update(&self, app: &str, update: MetadataUpdate<'_>) -> Result<()> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let raw: String = tx.query_row("SELECT data FROM platform WHERE id=1", [], |r| r.get(0))?;
        let data: Data = serde_json::from_str(&raw)?;
        ensure!(
            data.apps.contains_key(app),
            crate::portal::fault(404, "unknown game")
        );
        tx.execute("INSERT OR IGNORE INTO game_metadata(app) VALUES(?1)", [app])?;
        if let Some(expected) = update.complete_prompt {
            let (prompt, completed): (Option<String>, Option<String>) = tx.query_row(
                "SELECT art_prompt,art_prompt_completed_revision FROM game_metadata WHERE app=?1",
                [app],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(
                prompt.as_deref().map(hash).as_deref() == Some(expected)
                    && completed.as_deref() != Some(expected),
                crate::portal::fault(409, "art prompt changed or was already completed")
            );
            ensure!(
                update.art.is_some_and(|art| art.is_some()),
                "completion requires artwork"
            );
            tx.execute(
                "UPDATE game_metadata SET art_prompt_completed_revision=?2 WHERE app=?1",
                params![app, expected],
            )?;
        }
        if let Some(title) = update.title {
            let locked = tx.query_row(
                "SELECT title_locked FROM game_metadata WHERE app=?1",
                [app],
                |r| r.get::<_, i64>(0),
            )? != 0;
            let current: Option<String> =
                tx.query_row("SELECT title FROM game_metadata WHERE app=?1", [app], |r| {
                    r.get(0)
                })?;
            if locked && !update.override_lock && title != current.as_deref() {
                return Err(crate::portal::fault(
                    409,
                    "An admin renamed this game. The Library title stays through later publishes. Ask an admin to change it.",
                ));
            }
            if update.override_lock || title != current.as_deref() {
                tx.execute(
                    "UPDATE game_metadata SET title=?2,updated=?3,title_locked=CASE WHEN ?4=1 THEN 1 ELSE title_locked END WHERE app=?1",
                    params![app, title, now(), i64::from(update.override_lock)],
                )?;
            }
        }
        if let Some(art) = update.art {
            let revision = art.map(|bytes| {
                Sha256::digest(bytes)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            });
            tx.execute(
                "UPDATE game_metadata SET card_art=?2,card_art_revision=?3,updated=?4 WHERE app=?1",
                params![app, art, revision, now()],
            )?;
        }
        if let Some(methods) = update.input_methods {
            tx.execute(
                "UPDATE game_metadata SET input_methods=?2,updated=?3 WHERE app=?1",
                params![app, (!methods.is_empty()).then(|| methods.join(",")), now()],
            )?;
        }
        if let Some(description) = update.description {
            tx.execute(
                "UPDATE game_metadata SET description=?2,updated=?3 WHERE app=?1",
                params![app, description, now()],
            )?;
        }
        if let Some(prompt) = update.art_prompt {
            tx.execute(
                "UPDATE game_metadata SET art_prompt=?2,art_prompt_completed_revision=NULL,updated=?3 WHERE app=?1",
                params![app, prompt, now()],
            )?;
        }
        if let Some(models) = update.author_models {
            write_models(&tx, app, models)?;
        } else if let Some(author_model) = update.author_model {
            let models = author_model
                .map(|model| vec![model.to_owned()])
                .unwrap_or_default();
            write_models(&tx, app, &models)?;
        }
        if let Some(engine) = update.engine {
            tx.execute(
                "UPDATE game_metadata SET engine=?2,updated=?3 WHERE app=?1",
                params![app, engine, now()],
            )?;
        }
        if let Some(effort_level) = update.effort_level {
            tx.execute(
                "UPDATE game_metadata SET effort_level=?2,updated=?3 WHERE app=?1",
                params![app, effort_level, now()],
            )?;
        }
        if let Some(estimated_prompts) = update.estimated_prompts {
            tx.execute(
                "UPDATE game_metadata SET estimated_prompts=?2,updated=?3 WHERE app=?1",
                params![app, estimated_prompts.map(i64::from), now()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn metadata_art(&self, app: &str, revision: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.connection.lock().unwrap().query_row(
            "SELECT card_art FROM game_metadata WHERE app=?1 AND card_art_revision=?2 AND card_art IS NOT NULL",
            params![app,revision], |r| r.get(0),
        ).optional()?)
    }
}
