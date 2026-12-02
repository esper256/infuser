//! Garbage-collection clocks kept outside the rollback-compatible catalog.
use super::*;

const DRAFT_AGE: u64 = 7 * 24 * 60 * 60;
const SUCCESS_GRACE: u64 = 24 * 60 * 60;

pub(crate) fn initialize(c: &mut Connection) -> Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS build_storage_lifecycle(
            build_key TEXT PRIMARY KEY,
            first_seen INTEGER NOT NULL,
            last_activity INTEGER NOT NULL,
            last_success INTEGER,
            success_order INTEGER,
            eligible_since INTEGER
        );
        CREATE TABLE IF NOT EXISTS build_storage_sequence(
            id INTEGER PRIMARY KEY CHECK(id=1),
            value INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO build_storage_sequence VALUES(1,0);

        -- Seed unknown history conservatively at discovery, not at creation.
        INSERT OR IGNORE INTO build_storage_lifecycle(build_key,first_seen,last_activity)
        SELECT b.key,unixepoch(),unixepoch()
        FROM platform_catalog p,json_each(p.data,'$.builds') b;
        -- The active publication is the only success provable on first upgrade.
        UPDATE build_storage_sequence SET value=value+1 WHERE id=1 AND EXISTS (
            SELECT 1 FROM platform_catalog p,json_each(p.data,'$.apps') a
            JOIN build_storage_lifecycle b ON b.build_key=a.key || '/' || json_extract(a.value,'$.build')
            WHERE b.success_order IS NULL
        );
        UPDATE build_storage_lifecycle
        SET last_success=(SELECT json_extract(a.value,'$.updated')
                          FROM platform_catalog p,json_each(p.data,'$.apps') a
                          WHERE a.key || '/' || json_extract(a.value,'$.build')=build_key),
            success_order=(SELECT value FROM build_storage_sequence WHERE id=1)
        WHERE success_order IS NULL AND build_key IN (
            SELECT a.key || '/' || json_extract(a.value,'$.build')
            FROM platform_catalog p,json_each(p.data,'$.apps') a
        );

        -- Even the old writable compatibility view routes catalog edits through
        -- this table. Do not depend on a new binary to recognize promotions.
        CREATE TRIGGER IF NOT EXISTS storage_lifecycle_catalog AFTER UPDATE OF data ON platform_catalog
        WHEN OLD.data != NEW.data
        BEGIN
            DELETE FROM build_storage_lifecycle
            WHERE build_key NOT IN (SELECT key FROM json_each(NEW.data,'$.builds'));
            INSERT INTO build_storage_lifecycle(build_key,first_seen,last_activity)
            SELECT b.key,unixepoch(),unixepoch()
            FROM json_each(NEW.data,'$.builds') b
            WHERE NOT EXISTS (
                SELECT 1 FROM json_each(OLD.data,'$.builds') prior
                WHERE prior.key=b.key AND prior.value=b.value
            )
            ON CONFLICT(build_key) DO UPDATE SET
                last_activity=max(last_activity,excluded.last_activity);
            -- Re-queuing a build may leave its ready flag unchanged.
            UPDATE build_storage_lifecycle SET last_activity=max(last_activity,unixepoch())
            WHERE build_key IN (
                SELECT q.key || '/' || json_extract(q.value,'$.build')
                FROM json_each(NEW.data,'$.pending_promotions') q
                WHERE NOT EXISTS (
                    SELECT 1 FROM json_each(OLD.data,'$.pending_promotions') prior
                    WHERE prior.key=q.key AND prior.value=q.value
                )
            );
            -- A publication ID distinguishes republishing a build from a
            -- visibility-only catalog edit, even within one clock second.
            UPDATE build_storage_sequence SET value=value+1 WHERE id=1 AND EXISTS (
                SELECT 1 FROM json_each(NEW.data,'$.apps') a
                WHERE NOT EXISTS (
                    SELECT 1 FROM json_each(OLD.data,'$.apps') prior
                    WHERE prior.key=a.key
                    AND json_extract(prior.value,'$.build') IS json_extract(a.value,'$.build')
                    AND json_extract(prior.value,'$.publication') IS json_extract(a.value,'$.publication')
                    AND json_extract(prior.value,'$.updated') IS json_extract(a.value,'$.updated')
                )
            );
            UPDATE build_storage_lifecycle
            SET last_success=(SELECT json_extract(a.value,'$.updated')
                              FROM json_each(NEW.data,'$.apps') a
                              WHERE a.key || '/' || json_extract(a.value,'$.build')=build_key),
                success_order=(SELECT value FROM build_storage_sequence WHERE id=1),
                eligible_since=NULL
            WHERE build_key IN (
                SELECT a.key || '/' || json_extract(a.value,'$.build')
                FROM json_each(NEW.data,'$.apps') a
                WHERE NOT EXISTS (
                    SELECT 1 FROM json_each(OLD.data,'$.apps') prior
                    WHERE prior.key=a.key
                    AND json_extract(prior.value,'$.build') IS json_extract(a.value,'$.build')
                    AND json_extract(prior.value,'$.publication') IS json_extract(a.value,'$.publication')
                    AND json_extract(prior.value,'$.updated') IS json_extract(a.value,'$.updated')
                )
            );
        END;

        CREATE TRIGGER IF NOT EXISTS storage_lifecycle_server_insert AFTER INSERT ON server_builds
        BEGIN
            UPDATE build_storage_lifecycle SET last_activity=max(last_activity,unixepoch())
            WHERE build_key=NEW.build_key;
        END;
        CREATE TRIGGER IF NOT EXISTS storage_lifecycle_server_update AFTER UPDATE ON server_builds
        WHEN OLD.declaration != NEW.declaration
        BEGIN
            UPDATE build_storage_lifecycle SET last_activity=max(last_activity,unixepoch())
            WHERE build_key=NEW.build_key;
        END;",
    )?;
    tx.commit()?;
    Ok(())
}

/// Same-size successful replacements may leave the JSON unchanged.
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
            if let Some(since) = row.eligible_since {
                if time.saturating_sub(since) >= SUCCESS_GRACE {
                    result.push(row.key);
                }
            } else {
                tx.execute(
                    "UPDATE build_storage_lifecycle SET eligible_since=?2 WHERE build_key=?1",
                    params![row.key, time],
                )?;
            }
        } else if time.saturating_sub(row.first_seen.max(row.last_activity)) >= DRAFT_AGE {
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
    for launch in data.launches.values().filter(|launch| launch.live(time)) {
        protected.insert(format!("{}/{}", launch.app, launch.build));
    }
    for (key, job) in &data.server_builds {
        if job.active() {
            protected.insert(key.clone());
        }
    }
    Ok(aged_candidates(tx, &current, protected, time)?
        .into_iter()
        .filter(|key| data.builds.contains_key(key))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<Connection> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE platform_catalog(id INTEGER PRIMARY KEY, data TEXT NOT NULL);
             CREATE TABLE server_builds(build_key TEXT PRIMARY KEY,declaration TEXT NOT NULL);
             INSERT INTO platform_catalog VALUES(1,'{
               \"apps\":{\"game\":{\"build\":\"one\",\"updated\":100}},\"pending_promotions\":{},
               \"builds\":{\"game/one\":{\"ready\":true},\"game/two\":{\"ready\":false},
                          \"game/three\":{\"ready\":false},\"game/draft\":{\"ready\":false}}
             }');
             CREATE VIEW platform AS SELECT * FROM platform_catalog;
             CREATE TRIGGER platform_update INSTEAD OF UPDATE ON platform BEGIN
                 UPDATE platform_catalog SET data=NEW.data WHERE id=NEW.id;
             END;",
        )?;
        Ok(c)
    }

    fn publish(c: &Connection, build: &str, publication: &str) -> Result<()> {
        c.execute(
            "UPDATE platform SET data=json_set(data,'$.apps.game',json_object(
                'build',?1,'publication',?2,'updated',100))",
            params![build, publication],
        )?;
        Ok(())
    }

    #[test]
    fn tracks_distinct_successes_through_legacy_view_and_republish() -> Result<()> {
        let mut c = fixture()?;
        initialize(&mut c)?;
        publish(&c, "two", "publication-two")?;
        publish(&c, "three", "publication-three")?;
        publish(&c, "two", "publication-two-again")?;
        c.execute_batch(
            "UPDATE platform SET data=json_set(data,'$.apps.game.listed',json('false'));",
        )?;
        assert_eq!(
            c.query_row(
                "SELECT value FROM build_storage_sequence WHERE id=1",
                [],
                |r| r.get::<_, u64>(0)
            )?,
            4
        );
        initialize(&mut c)?;
        let tx = c.transaction()?;
        let current = BTreeMap::from([("game".into(), "game/two".into())]);
        let now: u64 = tx.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
        assert!(aged_candidates(&tx, &current, BTreeSet::new(), now)?.is_empty());
        assert_eq!(
            aged_candidates(&tx, &current, BTreeSet::new(), now + SUCCESS_GRACE)?,
            vec!["game/one"]
        );
        // A live reference clears the grace; releasing it starts a new grace.
        assert!(
            aged_candidates(
                &tx,
                &current,
                BTreeSet::from(["game/one".into()]),
                now + SUCCESS_GRACE
            )?
            .is_empty()
        );
        assert!(aged_candidates(&tx, &current, BTreeSet::new(), now + SUCCESS_GRACE)?.is_empty());
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn protects_legacy_drafts_and_refreshes_upload_clock_without_size_change() -> Result<()> {
        let mut c = fixture()?;
        initialize(&mut c)?;
        let tx = c.transaction()?;
        let now: u64 = tx.query_row(
            "SELECT min(first_seen) FROM build_storage_lifecycle",
            [],
            |r| r.get(0),
        )?;
        touch(&tx, "game/draft", now + DRAFT_AGE - 1)?;
        let current = BTreeMap::from([("game".into(), "game/one".into())]);
        assert!(aged_candidates(&tx, &current, BTreeSet::new(), now + DRAFT_AGE - 1)?.is_empty());
        let candidates = aged_candidates(&tx, &current, BTreeSet::new(), now + DRAFT_AGE)?;
        assert!(candidates.contains(&"game/two".into()));
        assert!(candidates.contains(&"game/three".into()));
        assert!(!candidates.contains(&"game/draft".into()));
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn queued_is_not_success_and_removed_build_reuse_starts_fresh() -> Result<()> {
        let mut c = fixture()?;
        initialize(&mut c)?;
        c.execute_batch(
            "UPDATE platform SET data=json_set(data,'$.pending_promotions.game',
                json_object('build','two','queued_at',100),'$.builds.\"game/two\".ready',json('true'));",
        )?;
        let queued: Option<u64> = c.query_row(
            "SELECT success_order FROM build_storage_lifecycle WHERE build_key='game/two'",
            [],
            |r| r.get(0),
        )?;
        assert!(queued.is_none());
        publish(&c, "two", "publication-two")?;
        publish(&c, "one", "publication-one")?;
        c.execute_batch(
            "UPDATE platform SET data=json_remove(data,'$.builds.\"game/two\"');
             UPDATE platform SET data=json_set(data,'$.builds.\"game/two\"',json_object('ready',false));",
        )?;
        let success: Option<u64> = c.query_row(
            "SELECT success_order FROM build_storage_lifecycle WHERE build_key='game/two'",
            [],
            |r| r.get(0),
        )?;
        assert!(success.is_none());
        Ok(())
    }
}
