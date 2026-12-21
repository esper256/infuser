//! SDK progress is independent of checkpoint history. Authorization and the
//! write use the same SQLite transaction, including beta and visit checks.
use super::*;
use crate::portal::fault;
use crate::sdk_contract::catalog::{Features, Order};
use serde_json::{Value, json};

pub(crate) fn initialize(c: &Connection) -> Result<()> {
    // Previous hosts also update the platform view on open. Reject that
    // transaction before a writer unaware of target 1 can drop declarations.
    c.execute_batch("
        CREATE TABLE IF NOT EXISTS sdk_writer(id INTEGER PRIMARY KEY CHECK(id=1));
        CREATE TRIGGER IF NOT EXISTS require_sdk_writer INSTEAD OF UPDATE ON platform
          WHEN EXISTS(SELECT 1 FROM sdk_targets) AND NOT EXISTS(SELECT 1 FROM sdk_writer)
          BEGIN SELECT RAISE(ABORT,'This database contains SDK target 1 games. Use a compatible host with target 1 support (Infuser SDK 1.0 or later).'); END;
        CREATE TRIGGER IF NOT EXISTS remove_sdk_target AFTER DELETE ON sdk_manifests
          WHEN EXISTS(SELECT 1 FROM sdk_targets WHERE build_key=OLD.build_key)
          BEGIN
            SELECT RAISE(ABORT,'SDK target would be lost') WHERE NOT EXISTS(SELECT 1 FROM sdk_writer);
            DELETE FROM sdk_targets WHERE build_key=OLD.build_key;
          END;
        CREATE TABLE IF NOT EXISTS sdk_catalog(
          app TEXT, kind TEXT, id TEXT, definition TEXT NOT NULL, art_hash TEXT,
          PRIMARY KEY(app,kind,id)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS sdk_art(
          app TEXT, digest TEXT, bytes BLOB NOT NULL, PRIMARY KEY(app,digest)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS sdk_progress(
          app TEXT, deployment TEXT, beta TEXT, player TEXT, kind TEXT, id TEXT,
          value INTEGER NOT NULL, recorded INTEGER NOT NULL, source TEXT NOT NULL,
          PRIMARY KEY(app,deployment,beta,player,kind,id)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS sdk_rates(
          launch TEXT PRIMARY KEY, bucket INTEGER NOT NULL, count INTEGER NOT NULL) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS sdk_milestones(
          launch TEXT, phase TEXT, observed INTEGER NOT NULL, PRIMARY KEY(launch,phase)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS sdk_start_counts(
          build_key TEXT PRIMARY KEY, launches INTEGER NOT NULL, interactive INTEGER NOT NULL) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS count_sdk_start AFTER INSERT ON runtime_launches
          WHEN NOT coalesce(json_extract(NEW.data,'$.beta'),0)
          BEGIN
            INSERT INTO sdk_start_counts(build_key,launches,interactive)
              SELECT build_key,1,0 FROM sdk_targets
              WHERE build_key=json_extract(NEW.data,'$.app')||'/'||json_extract(NEW.data,'$.build')
              ON CONFLICT(build_key) DO UPDATE SET launches=launches+1;
          END;
        CREATE TRIGGER IF NOT EXISTS count_sdk_interactive AFTER INSERT ON sdk_milestones
          WHEN NEW.phase='interactive'
          BEGIN
            UPDATE sdk_start_counts SET interactive=interactive+1 WHERE build_key=(
              SELECT json_extract(data,'$.app')||'/'||json_extract(data,'$.build')
              FROM runtime_launches WHERE id=NEW.launch AND NOT coalesce(json_extract(data,'$.beta'),0));
          END;
        CREATE TRIGGER IF NOT EXISTS forget_sdk_starts AFTER DELETE ON sdk_targets
          BEGIN DELETE FROM sdk_start_counts WHERE build_key=OLD.build_key; END;
        CREATE TRIGGER IF NOT EXISTS end_sdk_tracking AFTER DELETE ON runtime_launches
          BEGIN DELETE FROM sdk_rates WHERE launch=OLD.id; DELETE FROM sdk_milestones WHERE launch=OLD.id; END;")?;
    Ok(())
}

pub(crate) fn art_bytes(c: &Connection) -> Result<u64> {
    Ok(c.query_row(
        "SELECT coalesce(sum(length(bytes)),0) FROM sdk_art",
        [],
        |row| row.get(0),
    )?)
}

pub(crate) fn clear_beta(tx: &Transaction<'_>, app: &str) -> Result<()> {
    tx.execute("DELETE FROM sdk_progress WHERE app=?1 AND beta!=''", [app])?;
    Ok(())
}

pub(crate) fn purge(tx: &Transaction<'_>, app: &str) -> Result<()> {
    tx.execute("DELETE FROM sdk_progress WHERE app=?1", [app])?;
    tx.execute("DELETE FROM sdk_catalog WHERE app=?1", [app])?;
    tx.execute("DELETE FROM sdk_art WHERE app=?1", [app])?;
    Ok(())
}

// The catalog outlives individual builds. Active IDs may get presentation
// edits. A retired ID can return only by restoring a previously live build.
pub(crate) fn check_awards(
    tx: &Transaction<'_>,
    app: &str,
    current: Option<&Features>,
    next: &Features,
) -> Result<()> {
    let mut known = tx.prepare(
        "SELECT EXISTS(SELECT 1 FROM sdk_catalog WHERE app=?1 AND kind='award' AND id=?2)",
    )?;
    for award in next.awards() {
        if current.is_some_and(|f| f.awards().iter().any(|a| a.id == award.id)) {
            continue;
        }
        ensure!(
            !known.query_row(params![app, award.id], |row| row.get::<_, bool>(0))?,
            fault(
                409,
                &format!(
                    "Achievement ID '{}' is retired. Choose a new ID or restore a previously live build.",
                    award.id
                )
            )
        );
    }
    Ok(())
}

pub(crate) fn activate(
    tx: &Transaction<'_>,
    app: &str,
    features: &Features,
    icons: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    for best in features.bests() {
        let previous: Option<String> = tx
            .query_row(
                "SELECT definition FROM sdk_catalog WHERE app=?1 AND kind='best' AND id=?2",
                params![app, best.id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = previous {
            let old: crate::sdk_contract::catalog::Best = serde_json::from_str(&raw)?;
            ensure!(
                old.rules == best.rules && old.order == best.order && old.unit == best.unit,
                fault(409, "Changed scoring rules need a new best ID.")
            );
        }
        tx.execute(
            "INSERT OR REPLACE INTO sdk_catalog(app,kind,id,definition) VALUES(?1,'best',?2,?3)",
            params![app, best.id, serde_json::to_string(best)?],
        )?;
    }
    for award in features.awards() {
        let mut digest = None;
        if let Some(path) = &award.icon {
            let bytes = icons.get(path).context("missing verified award art")?;
            let key = crate::card_art::sha256_hex(bytes);
            tx.execute(
                "INSERT OR IGNORE INTO sdk_art VALUES(?1,?2,?3)",
                params![app, key, bytes],
            )?;
            digest = Some(key);
        }
        tx.execute(
            "INSERT OR REPLACE INTO sdk_catalog VALUES(?1,'award',?2,?3,?4)",
            params![app, award.id, serde_json::to_string(award)?, digest],
        )?;
    }
    if !features.awards().is_empty() {
        tx.execute("DELETE FROM sdk_art WHERE app=?1 AND NOT EXISTS(SELECT 1 FROM sdk_catalog WHERE app=?1 AND art_hash=digest)",[app])?;
        let bytes: u64 = tx.query_row(
            "SELECT COALESCE(sum(length(bytes)),0) FROM sdk_art WHERE app=?1",
            [app],
            |r| r.get(0),
        )?;
        ensure!(
            bytes <= 8 * 1024 * 1024,
            fault(
                413,
                "Retained achievement artwork exceeds 8 MiB for this game."
            )
        );
    }
    Ok(())
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    Play,
    Restore,
}
impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Restore => "restore",
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MatchResult {
    #[serde(default)]
    achievements: Vec<String>,
    #[serde(default)]
    bests: std::collections::BTreeMap<String, i64>,
}

pub(crate) enum Request<'a> {
    Game {
        token_hash: &'a str,
        host: &'a str,
        op: Operation,
    },
    Server {
        seat: &'a crate::connections::Identity,
        batch: MatchResult,
    },
}

pub(crate) enum Operation {
    Mark(String),
    Earned,
    Report(Vec<String>, Source),
    ReadBest(String),
    Best(String, i64, u32, Source),
}

impl Database {
    // Lifetime counters for retained public builds only. The per-launch
    // milestone key makes repeat marks idempotent, even after a lost reply.
    pub(crate) fn sdk_start_counts(&self) -> Result<Vec<Value>> {
        let c = self.connection.lock().unwrap();
        let mut query = c.prepare(
            "SELECT build_key,launches,interactive FROM sdk_start_counts ORDER BY build_key",
        )?;
        Ok(query
            .query_map([], |row| {
                Ok(json!({
                    "build":row.get::<_,String>(0)?,
                    "launches":row.get::<_,u64>(1)?,
                    "interactive":row.get::<_,u64>(2)?
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn progress(&self, request: Request<'_>, records: bool) -> Result<Value> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let d = self.cached_catalog(&tx)?;
        let (id, l) = match &request {
            Request::Game {
                token_hash, host, ..
            } => {
                let (id, l) = activity::lookup(&tx, token_hash)?
                    .ok_or_else(|| denied(None, 401, LaunchEnd::Unknown))?;
                if l.host != *host {
                    return Err(denied(Some(&id), 401, LaunchEnd::WrongHost));
                }
                (id, l)
            }
            Request::Server { seat, .. } => {
                let raw: String = tx
                    .query_row(
                        "SELECT data FROM runtime_launches WHERE id=?1",
                        [&seat.launch_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| fault(403, "Launch unavailable."))?;
                let l: Launch = serde_json::from_str(&raw)?;
                ensure!(
                    records
                        && !l.guest
                        && !d.launch_is_beta(&l)
                        && l.runtime_id() == seat.runtime_id()
                        && l.app == seat.app_id
                        && l.build == seat.build_id
                        && d.player_id(&l.email) == seat.player_id,
                    fault(403, "Results unavailable for this seat.")
                );
                (seat.launch_id.clone(), l)
            }
        };
        d.authorize_launch(&id, &l, now())?;
        let sdk = d
            .launch_build(&id, &l)?
            .manifest
            .sdk
            .as_ref()
            .filter(|s| s.target == Some(1))
            .ok_or_else(|| fault(422, "This build does not declare target 1."))?;
        // A single fixed window per authorized launch bounds report traffic.
        let allowed = tx.execute(
            "INSERT INTO sdk_rates VALUES(?1,?2,1)
            ON CONFLICT(launch) DO UPDATE SET bucket=excluded.bucket,
              count=CASE WHEN bucket=excluded.bucket THEN count+1 ELSE 1 END
            WHERE bucket!=excluded.bucket OR count<120",
            params![id, now() / 60],
        )?;
        ensure!(
            allowed == 1,
            fault(429, "Too many SDK calls. Retry in a minute.")
        );
        // Keep the rate charge even if an invalid batch rolls back.
        tx.execute_batch("SAVEPOINT sdk_call")?;
        let result = (|| -> Result<Value> {
            if let Request::Game {
                op: Operation::Mark(phase),
                ..
            } = &request
            {
                ensure!(
                    matches!(phase.as_str(), "interactive" | "gameplay"),
                    fault(422, "Unknown launch phase.")
                );
                tx.execute(
                    "INSERT OR IGNORE INTO sdk_milestones VALUES(?1,?2,?3)",
                    params![id, phase, now()],
                )?;
                return Ok(json!({"status":"accepted"}));
            }
            if l.guest || !records {
                return Ok(json!({"status":"unavailable"}));
            }
            let beta = if d.launch_is_beta(&l) {
                ensure!(
                    d.held_build(&l.app) == Some(&l.build) && d.beta_owner(&l.app, &l.email),
                    fault(403, "This beta ended.")
                );
                l.build.as_str()
            } else {
                ""
            };
            let player = d.player_id(&l.email);
            let scope = params![l.app, l.runtime_id(), beta, player];
            let f = &sdk.features;
            let apply = |op| -> Result<Value> {
                let value = match op {
                    Operation::Mark(_) => unreachable!(),
                    Operation::Earned | Operation::Report(..) if f.awards.is_none() => {
                        return Err(fault(422, "No achievement catalog."));
                    }
                    Operation::Earned => {
                        let mut q=tx.prepare("SELECT id FROM sdk_progress WHERE app=?1 AND deployment=?2 AND beta=?3 AND player=?4 AND kind='award' ORDER BY id")?;
                        let ids = q
                            .query_map(scope, |r| r.get::<_, String>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        json!({"status":"ok","ids":ids})
                    }
                    Operation::Report(ids, source) => {
                        ensure!(
                            ids.len() <= crate::sdk_contract::catalog::MAX_AWARDS,
                            fault(422, "Too many achievements.")
                        );
                        let mut added = Vec::new();
                        for key in ids {
                            let current = f.awards().iter().any(|a| a.id == key);
                            if !current {
                                let retired=matches!(source,Source::Restore) && tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM sdk_catalog WHERE app=?1 AND kind='award' AND id=?2)",
                            params![l.app,key], |r|r.get::<_,bool>(0))?;
                                ensure!(retired, fault(422, "Unknown achievement."));
                            }
                            let inserted = tx.execute(
                        "INSERT OR IGNORE INTO sdk_progress VALUES(?1,?2,?3,?4,'award',?5,1,?6,?7)",
                        params![
                            l.app,
                            l.runtime_id(),
                            beta,
                            player,
                            key,
                            now(),
                            source.label()
                        ],
                    )?;
                            if inserted == 1 && matches!(source, Source::Play) {
                                added.push(key);
                            }
                        }
                        json!({"status":"recorded","added":added})
                    }
                    Operation::ReadBest(key) => {
                        ensure!(
                            f.bests().iter().any(|b| b.id == key),
                            fault(422, "Unknown best.")
                        );
                        let value: Option<i64> = tx.query_row(
                        "SELECT max(value) FROM sdk_progress WHERE app=?1 AND deployment=?2 AND beta=?3 AND player=?4 AND kind='best' AND id=?5",
                        params![l.app, l.runtime_id(), beta, player, key], |r| r.get(0))?;
                        json!({"status":"ok","value":value})
                    }
                    Operation::Best(key, value, rules, source) => {
                        let best = f
                            .bests()
                            .iter()
                            .find(|b| b.id == key)
                            .ok_or_else(|| fault(422, "Unknown best."))?;
                        ensure!(
                            best.rules == rules
                                && value.unsigned_abs()
                                    <= crate::sdk_contract::catalog::MAX_VALUE as u64,
                            fault(422, "Invalid best value or rules.")
                        );
                        tx.execute("INSERT INTO sdk_progress VALUES(?1,?2,?3,?4,'best',?5,?6,?7,?8)
                    ON CONFLICT DO UPDATE SET value=excluded.value, recorded=excluded.recorded, source=excluded.source
                    WHERE CASE WHEN ?9 THEN excluded.value < value ELSE excluded.value > value END",
                    params![l.app,l.runtime_id(),beta,player,key,value,now(),source.label(),best.order==Order::Min])?;
                        let result:i64=tx.query_row("SELECT value FROM sdk_progress WHERE app=?1 AND deployment=?2 AND beta=?3 AND player=?4 AND kind='best' AND id=?5",params![l.app,l.runtime_id(),beta,player,key],|r|r.get(0))?;
                        json!({"status":"recorded","value":result})
                    }
                };
                Ok(value)
            };
            match request {
                Request::Game { op, .. } => apply(op),
                Request::Server { batch, .. } => {
                    ensure!(
                        !batch.achievements.is_empty() || !batch.bests.is_empty(),
                        fault(422, "Empty result.")
                    );
                    ensure!(
                        batch.bests.len() <= crate::sdk_contract::catalog::MAX_BESTS,
                        fault(422, "Too many bests.")
                    );
                    for (key, value) in batch.bests {
                        let rules = f
                            .bests()
                            .iter()
                            .find(|b| b.id == key)
                            .ok_or_else(|| fault(422, "Unknown best."))?
                            .rules;
                        apply(Operation::Best(key, value, rules, Source::Play))?;
                    }
                    if !batch.achievements.is_empty() {
                        apply(Operation::Report(batch.achievements, Source::Play))?;
                    }
                    Ok(json!({"status":"recorded"}))
                }
            }
        })();
        if result.is_err() {
            tx.execute_batch("ROLLBACK TO sdk_call")?;
        }
        tx.execute_batch("RELEASE sdk_call")?;
        tx.commit()?;
        result
    }
}
