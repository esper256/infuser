//! Garbage-collection clocks kept outside the rollback-compatible catalog.
use super::*;
use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt};

const DRAFT_AGE: u64 = 7 * 24 * 60 * 60;
const SUCCESS_GRACE: u64 = 24 * 60 * 60;

pub(crate) fn mode(state_dir: &Path) -> Result<String> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state_dir.join("storage-cleanup.mode"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok("off".to_owned());
        }
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 64,
        "invalid storage-cleanup.mode file"
    );
    let mut text = String::new();
    file.take(65).read_to_string(&mut text)?;
    ensure!(
        text.len() <= 64 && matches!(text.trim(), "off" | "report" | "delete"),
        "invalid storage-cleanup.mode"
    );
    Ok(text.trim().to_owned())
}

pub(crate) fn enabled(state_dir: &Path) -> bool {
    mode(state_dir).is_ok_and(|m| m != "off")
}

pub(crate) fn initialize(c: &mut Connection) -> Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS build_storage_lifecycle(
            build_key TEXT PRIMARY KEY,
            first_seen INTEGER NOT NULL,
            last_activity INTEGER NOT NULL,
            last_success INTEGER,
            success_order INTEGER,
            eligible_since INTEGER,
            build_created INTEGER
        );
        CREATE TABLE IF NOT EXISTS build_storage_sequence(
            id INTEGER PRIMARY KEY CHECK(id=1),
            value INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO build_storage_sequence VALUES(1,0);
        CREATE TABLE IF NOT EXISTS storage_pending_delete(
            build_key TEXT PRIMARY KEY,
            automatic INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    let has_generation: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('build_storage_lifecycle')
                        WHERE name='build_created')",
        [],
        |r| r.get(0),
    )?;
    if !has_generation {
        tx.execute(
            "ALTER TABLE build_storage_lifecycle ADD COLUMN build_created INTEGER",
            [],
        )?;
    }
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('build_storage_lifecycle') WHERE name='was_live')",
        [], |r| r.get::<_, bool>(0),
    )? {
        tx.execute("ALTER TABLE build_storage_lifecycle ADD COLUMN was_live INTEGER NOT NULL DEFAULT 0", [])?;
    }
    reconcile_build_clocks(&tx, now())?;
    tx.commit()?;
    Ok(())
}

/// Reconcile only at startup and a cleanup pass, never every catalog write.
/// Unknown legacy activity is observed now, not inferred from immutable
/// creation time. A different creation time after an older daemon ran means
/// a reused build ID is a new generation.
fn reconcile_build_clocks(tx: &Transaction<'_>, time: u64) -> Result<()> {
    tx.execute(
        "DELETE FROM build_storage_lifecycle WHERE NOT EXISTS (
            SELECT 1 FROM platform_catalog p,json_each(p.data,'$.builds') b
            WHERE p.id=1 AND b.key=build_key
            AND (build_created IS NULL OR build_created IS json_extract(b.value,'$.created'))
         )",
        [],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO build_storage_lifecycle
            (build_key,first_seen,last_activity,build_created)
         SELECT b.key,?1,?1,json_extract(b.value,'$.created')
         FROM platform_catalog p,json_each(p.data,'$.builds') b WHERE p.id=1",
        [time],
    )?;
    tx.execute(
        "UPDATE build_storage_lifecycle
         SET build_created=(SELECT json_extract(b.value,'$.created')
                            FROM platform_catalog p,json_each(p.data,'$.builds') b
                            WHERE p.id=1 AND b.key=build_key)
         WHERE build_created IS NULL",
        [],
    )?;
    // The active publication is the only historical success that we can
    // establish for previously untracked builds. Do not refresh known clocks
    // or manufacture a previous successful build on every reopen.
    tx.execute(
        "UPDATE build_storage_sequence SET value=value+1 WHERE id=1 AND EXISTS (
            SELECT 1 FROM platform_catalog p,json_each(p.data,'$.apps') a
            JOIN build_storage_lifecycle b ON b.build_key=a.key || '/' || json_extract(a.value,'$.build')
            WHERE p.id=1 AND b.success_order IS NULL
         )",
        [],
    )?;
    tx.execute(
        "UPDATE build_storage_lifecycle
         SET last_success=(SELECT json_extract(a.value,'$.updated')
                           FROM platform_catalog p,json_each(p.data,'$.apps') a
                           WHERE p.id=1 AND a.key || '/' || json_extract(a.value,'$.build')=build_key),
             success_order=(SELECT value FROM build_storage_sequence WHERE id=1)
         WHERE success_order IS NULL AND build_key IN (
             SELECT a.key || '/' || json_extract(a.value,'$.build')
             FROM platform_catalog p,json_each(p.data,'$.apps') a WHERE p.id=1
         )",
        [],
    )?;
    Ok(())
}

/// Explicitly record committed publication activity, including same-size uploads.
pub(crate) fn touch(tx: &Transaction<'_>, key: &str, time: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO build_storage_lifecycle(build_key,first_seen,last_activity)
         VALUES(?1,?2,?2)
         ON CONFLICT(build_key) DO UPDATE SET
         last_activity=max(last_activity,excluded.last_activity)",
        params![key, time],
    )?;
    Ok(())
}

/// Only an actual committed promotion (not queueing or ready packaging).
/// Multiple publications in one second still have a strict success order.
pub(crate) fn mark_success(tx: &Transaction<'_>, key: &str, time: u64) -> Result<()> {
    touch(tx, key, time)?;
    tx.execute(
        "UPDATE build_storage_sequence SET value=value+1 WHERE id=1",
        [],
    )?;
    tx.execute(
        "UPDATE build_storage_lifecycle SET last_success=?2,
            success_order=(SELECT value FROM build_storage_sequence WHERE id=1),
            eligible_since=NULL WHERE build_key=?1",
        params![key, time],
    )?;
    Ok(())
}

// Private betas also have successful storage clocks. Only live activation
// grants rollback eligibility. Retirement forgets this with the build clock.
pub(crate) fn record_live(tx: &Transaction<'_>, key: &str) -> Result<()> {
    tx.execute(
        "UPDATE build_storage_lifecycle SET was_live=1 WHERE build_key=?1 AND was_live=0",
        [key],
    )?;
    Ok(())
}

pub(crate) fn was_live(c: &Connection, key: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM build_storage_lifecycle WHERE build_key=?1 AND was_live=1)",
        [key],
        |r| r.get(0),
    )?)
}

/// Forget the clock at catalog retirement; pending filesystem deletion is a
/// different durable record and must survive until those files are removed.
pub(crate) fn forget(tx: &Transaction<'_>, key: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM build_storage_lifecycle WHERE build_key=?1",
        [key],
    )?;
    Ok(())
}

struct Clock {
    key: String,
    first_seen: u64,
    last_activity: u64,
    success_order: Option<u64>,
    eligible_since: Option<u64>,
}

fn aged_candidates(
    tx: &Transaction<'_>,
    current: &BTreeMap<String, String>,
    mut protected: BTreeSet<String>,
    time: u64,
    ignore_age: bool,
) -> Result<Vec<String>> {
    let rows = {
        let mut stmt = tx.prepare(
            "SELECT build_key,first_seen,last_activity,success_order,eligible_since
             FROM build_storage_lifecycle
             ORDER BY success_order DESC,build_key",
        )?;
        stmt.query_map([], |r| {
            Ok(Clock {
                key: r.get(0)?,
                first_seen: r.get(1)?,
                last_activity: r.get(2)?,
                success_order: r.get(3)?,
                eligible_since: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    protected.extend(current.values().cloned());
    let mut retained = BTreeMap::<String, usize>::new();
    // Preserve the active build and its most recent distinct predecessor.
    // Unpublished apps retain the two most recent successful builds.
    for row in &rows {
        let Some((app, _)) = row.key.split_once('/') else {
            continue;
        };
        if row.success_order.is_none() || current.get(app) == Some(&row.key) {
            continue;
        }
        let limit = if current.contains_key(app) { 1 } else { 2 };
        let count = retained.entry(app.to_string()).or_default();
        if *count < limit {
            protected.insert(row.key.clone());
            *count += 1;
        }
    }
    let mut result = Vec::new();
    for row in rows {
        if protected.contains(&row.key) {
            if row.eligible_since.is_some() {
                tx.execute(
                    "UPDATE build_storage_lifecycle SET eligible_since=NULL WHERE build_key=?1",
                    [&row.key],
                )?;
            }
        } else if row.success_order.is_some() {
            // Cap admission reuses this rule and skips only the grace wait.
            // It does not start a grace clock for builds it leaves in place.
            if ignore_age {
                result.push(row.key);
            } else if let Some(since) = row.eligible_since {
                if time.saturating_sub(since) >= SUCCESS_GRACE {
                    result.push(row.key);
                }
            } else {
                tx.execute(
                    "UPDATE build_storage_lifecycle SET eligible_since=?2 WHERE build_key=?1",
                    params![row.key, time],
                )?;
            }
        } else if ignore_age
            || time.saturating_sub(row.first_seen.max(row.last_activity)) >= DRAFT_AGE
        {
            result.push(row.key);
        }
    }
    Ok(result)
}

/// Run under the caller's immediate transaction with the current catalog and
/// launch rows hydrated. This records grace periods, not deletion authority.
/// Filesystem, native handoff and controller reservations are checked by the
/// removal path; all references must still be rechecked at actual removal.
pub(crate) fn record_candidates(
    tx: &Transaction<'_>,
    data: &Data,
    time: u64,
) -> Result<Vec<String>> {
    collect_candidates(tx, data, time, false)
}

fn collect_candidates(
    tx: &Transaction<'_>,
    data: &Data,
    time: u64,
    ignore_age: bool,
) -> Result<Vec<String>> {
    reconcile_build_clocks(tx, time)?;
    let current = data
        .apps
        .iter()
        .map(|(app, value)| (app.clone(), format!("{app}/{}", value.build)))
        .collect();
    let mut protected = BTreeSet::new();
    for deployment in data.deployments.values() {
        protected.insert(format!("{}/{}", deployment.app, deployment.active.build));
    }
    for (app, promotion) in &data.pending_promotions {
        protected.insert(format!("{app}/{}", promotion.build));
    }
    for (app, beta) in &data.betas {
        protected.insert(format!("{app}/{}", beta.build));
    }
    for launch in data.launches.values().filter(|launch| launch.live(time)) {
        protected.insert(format!("{}/{}", launch.app, launch.build));
    }
    for (key, job) in &data.server_builds {
        if job.active() {
            protected.insert(key.clone());
        }
    }
    Ok(aged_candidates(tx, &current, protected, time, ignore_age)?
        .into_iter()
        .filter(|key| data.builds.contains_key(key))
        .collect())
}

/// Oldest build for `app` that cleanup would already remove, ignoring only
/// the draft-age and success-grace clocks. Live, predecessor, beta, queued
/// work, and referenced builds stay out of this list.
pub(crate) fn admission_candidates(
    tx: &Transaction<'_>,
    data: &Data,
    app: &str,
    time: u64,
) -> Result<Vec<String>> {
    let prefix = format!("{app}/");
    let mut ranked = Vec::new();
    for key in collect_candidates(tx, data, time, true)? {
        if !key.starts_with(&prefix) {
            continue;
        }
        let rank: (u64, i64) = tx.query_row(
            "SELECT first_seen, rowid FROM build_storage_lifecycle WHERE build_key=?1",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ranked.push((rank.0, rank.1, key));
    }
    ranked.sort_by_key(|row| (row.0, row.1));
    Ok(ranked.into_iter().map(|row| row.2).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(created: u64, ready: bool) -> Result<Build> {
        Ok(Build {
            manifest: serde_json::from_value(serde_json::json!({
                "schema_version": 1,
                "app_id": "game",
                "title": "Test game",
                "play_modes": ["solo"],
                "solo_runtime": "client_only",
                "multiplayer": null
            }))?,
            server: None,
            spa: false,
            cross_origin_isolation: false,
            ready,
            created,
            files: Default::default(),
        })
    }

    /// Actual pre-feature platform-table shape, using the typed baseline
    /// catalog rather than a skeletal mock of the migration.
    fn legacy() -> Result<tempfile::TempDir> {
        let root = tempfile::tempdir()?;
        let c = Connection::open(root.path().join("platform.sqlite"))?;
        let mut d = Data::default();
        for (id, ready) in [
            ("one", true),
            ("two", false),
            ("three", false),
            ("draft", false),
        ] {
            d.builds.insert(format!("game/{id}"), build(42, ready)?);
        }
        d.apps.insert(
            "game".into(),
            App {
                publication: None,
                build: "one".into(),
                updated: 100,
                listed: true,
            },
        );
        c.execute_batch(
            "CREATE TABLE platform(id INTEGER PRIMARY KEY CHECK(id=1),data TEXT NOT NULL);",
        )?;
        c.execute(
            "INSERT INTO platform VALUES(1,?1)",
            [serde_json::to_string(&d)?],
        )?;
        Ok(root)
    }

    fn publish(db: &Database, build_id: &str, time: u64) -> Result<()> {
        db.edit_transaction(|d, tx| {
            let key = format!("game/{build_id}");
            d.builds.get_mut(&key).unwrap().ready = true;
            d.apps.insert(
                "game".into(),
                App {
                    publication: Some(secret()),
                    build: build_id.into(),
                    updated: time,
                    listed: true,
                },
            );
            mark_success(tx, &key, time)
        })
    }

    fn clock(db: &Database, key: &str) -> Result<(u64, u64, Option<u64>, Option<u64>)> {
        let c = db.connection.lock().unwrap();
        Ok(c.query_row(
            "SELECT first_seen,last_activity,last_success,success_order
             FROM build_storage_lifecycle WHERE build_key=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?)
    }

    #[test]
    fn upgrades_real_catalog_reopens_idempotently_without_triggers() -> Result<()> {
        let root = legacy()?;
        let db = Database::open(root.path())?;
        let one = clock(&db, "game/one")?;
        let draft = clock(&db, "game/draft")?;
        assert_eq!(one.2, Some(100));
        assert_eq!(one.3, Some(1));
        assert_eq!(draft.2, None);
        assert_eq!(draft.3, None);
        assert!(draft.0 >= 42 && draft.0 == draft.1);
        drop(db);
        let reopened = Database::open(root.path())?;
        assert_eq!(clock(&reopened, "game/one")?, one);
        assert_eq!(clock(&reopened, "game/draft")?, draft);
        let triggers: u64 = reopened.connection.lock().unwrap().query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name LIKE 'storage_lifecycle_%'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(triggers, 0);
        // Ordinary unrelated writes neither stamp activity nor advance success.
        reopened.edit(|d| {
            d.apps.get_mut("game").unwrap().listed = false;
            Ok(())
        })?;
        assert_eq!(clock(&reopened, "game/one")?, one);
        assert_eq!(clock(&reopened, "game/draft")?, draft);
        Ok(())
    }

    #[test]
    fn tracks_distinct_success_and_republish_without_write_triggers() -> Result<()> {
        let root = legacy()?;
        let db = Database::open(root.path())?;
        let time = now();
        publish(&db, "two", time)?;
        publish(&db, "three", time)?;
        publish(&db, "two", time)?;
        assert_eq!(clock(&db, "game/two")?.3, Some(4));
        assert_eq!(clock(&db, "game/three")?.3, Some(3));
        drop(db);
        let db = Database::open(root.path())?;
        let mut c = db.connection.lock().unwrap();
        let tx = c.transaction()?;
        let current = BTreeMap::from([("game".into(), "game/two".into())]);
        assert!(aged_candidates(&tx, &current, BTreeSet::new(), time, false)?.is_empty());
        assert_eq!(
            aged_candidates(&tx, &current, BTreeSet::new(), time + SUCCESS_GRACE, false)?,
            vec!["game/one"]
        );
        // A live reference clears the grace; releasing it starts a new grace.
        assert!(
            aged_candidates(
                &tx,
                &current,
                BTreeSet::from(["game/one".into()]),
                time + SUCCESS_GRACE,
                false,
            )?
            .is_empty()
        );
        assert!(
            aged_candidates(&tx, &current, BTreeSet::new(), time + SUCCESS_GRACE, false)?
                .is_empty()
        );
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn protects_queued_and_refreshes_same_size_upload_activity() -> Result<()> {
        let root = legacy()?;
        let db = Database::open(root.path())?;
        let time = clock(&db, "game/draft")?.0;
        db.edit_transaction(|d, tx| {
            d.builds.get_mut("game/two").unwrap().ready = true;
            d.pending_promotions.insert(
                "game".into(),
                PendingPromotion {
                    build: "two".into(),
                    listed: true,
                    queued_at: time,
                    allow_sdk_downgrade: false,
                    failure: None,
                },
            );
            touch(tx, "game/two", time)?;
            touch(tx, "game/draft", time + DRAFT_AGE - 1)
        })?;
        assert_eq!(clock(&db, "game/two")?.3, None);
        let candidates = db.edit_transaction(|d, tx| record_candidates(tx, d, time + DRAFT_AGE))?;
        assert!(candidates.contains(&"game/three".into()));
        assert!(!candidates.contains(&"game/one".into()));
        assert!(!candidates.contains(&"game/two".into()));
        assert!(!candidates.contains(&"game/draft".into()));
        Ok(())
    }

    #[test]
    fn retirement_and_older_binary_reuse_reset_clocks_and_success() -> Result<()> {
        let root = legacy()?;
        let db = Database::open(root.path())?;
        let time = now();
        publish(&db, "two", time)?;
        publish(&db, "one", time)?;
        db.edit_transaction(|d, tx| {
            d.builds.remove("game/two");
            forget(tx, "game/two")
        })?;
        db.edit_transaction(|d, tx| {
            d.builds.insert("game/two".into(), build(time, false)?);
            touch(tx, "game/two", time)
        })?;
        assert_eq!(clock(&db, "game/two")?, (time, time, None, None));
        publish(&db, "two", time)?;
        publish(&db, "one", time)?;
        drop(db);
        let db = Database::open(root.path())?;
        assert!(clock(&db, "game/two")?.3.is_some());
        // Simulate an older daemon that replaced a retired immutable ID
        // through the writable compatibility catalog without lifecycle helpers.
        db.edit(|d| {
            d.builds.insert("game/two".into(), build(time + 1, false)?);
            Ok(())
        })?;
        drop(db);
        let reopened = Database::open(root.path())?;
        assert_eq!(clock(&reopened, "game/two")?.3, None);
        Ok(())
    }

    #[test]
    fn explicit_mode_is_bounded_and_report_exercises_admission_guards() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let marker = dir.path().join("storage-cleanup.mode");
        assert_eq!(mode(dir.path())?, "off");
        assert!(!enabled(dir.path()));
        std::fs::write(&marker, "report\n")?;
        assert_eq!(mode(dir.path())?, "report");
        assert!(enabled(dir.path()));
        std::fs::write(&marker, "delete\n")?;
        assert!(enabled(dir.path()));
        std::fs::write(&marker, "x".repeat(65))?;
        assert!(mode(dir.path()).is_err());
        assert!(!enabled(dir.path()));
        std::fs::remove_file(&marker)?;
        std::os::unix::fs::symlink("missing", &marker)?;
        assert!(mode(dir.path()).is_err());
        Ok(())
    }
}
