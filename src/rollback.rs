//! Consistent platform snapshots taken before a release switch.
//!
//! Copies use SQLite's online backup API so a live WAL is included once, not as
//! a torn pair of database and log files. Each snapshot is integrity-checked and
//! copied again to prove it can be restored. One outgoing release is retained.

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

const CAPTURED: &[&str] = &["platform.sqlite"];
// Older snapshots also contain the publish request archive.
const RESTORABLE: &[&str] = &["platform.sqlite", "publish-captures/requests.sqlite"];
const PLAIN_FILES: &[&str] = &["state.json"];
const GIB: u64 = 1024 * 1024 * 1024;
const STORAGE_PINS: &str = "storage-rollback-pins.json";
const STORAGE_LOCK: &str = "storage-rollback.lock";
const MAX_PIN_BYTES: u64 = 4 * 1024 * 1024;

/// The root-owned snapshot stays private; the daemon receives only artifact
/// identifiers from the exact verified catalog and the identity of its source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoragePins {
    version: u32,
    snapshot_release: String,
    snapshot_sha256: String,
    captured_at: u64,
    daemon_release: String,
    #[serde(rename = "build_keys")]
    builds: BTreeSet<String>,
}

fn valid_build_key(key: &str) -> bool {
    key.split_once('/')
        .is_some_and(|(app, build)| crate::config::slug(app) && crate::config::slug(build))
}

fn valid_daemon_release(value: &str) -> bool {
    valid_release(value) || (value == "development" && crate::BUILD_SHA == "development")
}
fn validate_pins(pins: &StoragePins) -> Result<()> {
    ensure!(pins.version == 1, "unsupported storage rollback pins");
    ensure!(
        valid_release(&pins.snapshot_release) && valid_daemon_release(&pins.daemon_release),
        "invalid storage rollback release"
    );
    ensure!(
        pins.snapshot_sha256.len() == 64
            && pins
                .snapshot_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid storage rollback digest"
    );
    ensure!(
        pins.captured_at > 0 && pins.captured_at <= crate::controller::now().saturating_add(60),
        "invalid storage rollback capture time"
    );
    ensure!(
        pins.builds.iter().all(|key| valid_build_key(key)),
        "invalid storage rollback build key"
    );
    Ok(())
}

fn owner_of(file: &File, state_dir: &Path) -> Result<()> {
    let owner = state_dir.metadata()?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1,
        "storage rollback file must be a regular single-link file"
    );
    if meta.uid() != owner.uid() || meta.gid() != owner.gid() {
        // Change ownership through the descriptor, not an attacker-replaceable
        // pathname. A non-root daemon that cannot repair ownership fails closed.
        rustix::fs::fchown(
            file,
            Some(rustix::fs::Uid::from_raw(owner.uid())),
            Some(rustix::fs::Gid::from_raw(owner.gid())),
        )?;
    }
    if meta.permissions().mode() & 0o7777 != 0o600 {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// The updater/manual snapshot/restore and automatic cleanup must use this
/// same stable, never-renamed lock file. A busy cleanup may simply skip a pass.
pub(crate) fn storage_lock(state_dir: &Path, wait: bool) -> Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state_dir.join(STORAGE_LOCK))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1,
        "storage rollback lock must be a regular single-link file"
    );
    let deadline = std::time::Instant::now() + Duration::from_millis(250);
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock)
                if wait && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    owner_of(&file, state_dir)?;
    Ok(Some(file))
}

fn read_storage_pins(state_dir: &Path) -> Result<Option<StoragePins>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state_dir.join(STORAGE_PINS))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    let owner = state_dir.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == owner.uid()
            && meta.gid() == owner.gid()
            && meta.permissions().mode() & 0o7777 == 0o600,
        "storage rollback pins must be a private regular file owned by the state owner"
    );
    ensure!(
        meta.len() <= MAX_PIN_BYTES,
        "storage rollback pins exceed size limit"
    );
    let mut body = Vec::new();
    file.take(MAX_PIN_BYTES + 1).read_to_end(&mut body)?;
    ensure!(
        body.len() as u64 <= MAX_PIN_BYTES,
        "storage rollback pins exceed size limit"
    );
    let pins: StoragePins = serde_json::from_slice(&body)?;
    validate_pins(&pins)?;
    Ok(Some(pins))
}

/// Caller holds the storage lock through both eligibility and removal.
pub(crate) fn storage_pins(state_dir: &Path, daemon_release: &str) -> Result<BTreeSet<String>> {
    let pins = read_storage_pins(state_dir)?.context("storage rollback pins are missing")?;
    ensure!(
        valid_daemon_release(daemon_release) && pins.daemon_release == daemon_release,
        "storage rollback pins belong to a different daemon release"
    );
    Ok(pins.builds)
}

pub(crate) fn invalidate_storage_pins(state_dir: &Path) -> Result<()> {
    match fs::remove_file(state_dir.join(STORAGE_PINS)) {
        Ok(()) => File::open(state_dir)?.sync_all()?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn write_storage_pins(state_dir: &Path, pins: &StoragePins) -> Result<()> {
    validate_pins(pins)?;
    let bytes = serde_json::to_vec(pins)?;
    ensure!(
        bytes.len() as u64 <= MAX_PIN_BYTES,
        "storage rollback pins exceed size limit"
    );
    let mut temp = tempfile::NamedTempFile::new_in(state_dir)?;
    owner_of(temp.as_file(), state_dir)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    drop(temp.persist(state_dir.join(STORAGE_PINS))?);
    File::open(state_dir)?.sync_all()?;
    Ok(())
}

// Snapshotting does not depend on a daemon-owned lock. If cleanup is busy,
// remove its authorization before starting a snapshot and leave pins absent.
// A physical cleanup already underway has committed its catalog retirement;
// an in-flight retirement must read the pins again before deleting bytes.
fn snapshot_storage_guard(state_dir: &Path) -> Result<Option<File>> {
    let active =
        crate::platform::storage_lifecycle::mode(state_dir).is_ok_and(|mode| mode != "off");
    let lock = if active {
        match storage_lock(state_dir, true) {
            Ok(lock) => lock,
            Err(error) => {
                tracing::warn!(%error, "storage cleanup lock unavailable; snapshot will proceed with cleanup held");
                None
            }
        }
    } else {
        None
    };
    invalidate_storage_pins(state_dir)?;
    if active && lock.is_none() {
        tracing::warn!("storage cleanup is held until a coordinated snapshot refreshes the pins");
    }
    Ok(lock)
}

/// Updater binding happens only after capture and before incoming daemon startup.
pub(crate) fn bind_storage_pins(state_dir: &Path, daemon_release: &str) -> Result<()> {
    ensure!(
        valid_daemon_release(daemon_release),
        "invalid storage rollback daemon release"
    );
    if !crate::platform::storage_lifecycle::mode(state_dir).is_ok_and(|mode| mode != "off") {
        invalidate_storage_pins(state_dir)?;
        return Ok(());
    }
    let lock = match storage_lock(state_dir, true) {
        Ok(lock) => lock,
        Err(error) => {
            invalidate_storage_pins(state_dir)?;
            return Err(error);
        }
    };
    let Some(_lock) = lock else {
        invalidate_storage_pins(state_dir)?;
        return Ok(());
    };
    let Some(mut pins) = read_storage_pins(state_dir)? else {
        return Ok(());
    };
    pins.daemon_release = daemon_release.into();
    if let Err(error) = write_storage_pins(state_dir, &pins) {
        // If an atomic rename succeeded but directory sync failed, invalidate.
        // A failed binding must never leave a marker authorizing cleanup.
        let _ = invalidate_storage_pins(state_dir);
        return Err(error);
    }
    Ok(())
}

fn retained_snapshot(snapshot_dir: &Path, expected_snapshot_release: &str) -> Result<Snapshot> {
    let root = snapshot_dir.parent().context("snapshot root missing")?;
    let latest = read_snapshot(&root.join("latest.json"))?;
    ensure!(
        valid_release(expected_snapshot_release)
            && latest.version == 1
            && latest.verified
            && latest.release == expected_snapshot_release
            && latest.created > 0
            && latest.created <= crate::controller::now().saturating_add(60)
            && latest == read_snapshot(&snapshot_dir.join("snapshot.json"))?,
        "retained snapshot does not match expected rollback lineage"
    );
    let mut databases = latest
        .databases
        .iter()
        .filter(|record| record.path == "platform.sqlite");
    ensure!(
        databases.next().is_some_and(|record| {
            record.sha256.len() == 64
                && record
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) && databases.next().is_none()
            && latest
                .databases
                .iter()
                .all(|record| allowed_database(&record.path))
            && latest.files.iter().all(|record| allowed_file(&record.path)),
        "retained snapshot has no valid platform database record"
    );
    Ok(latest)
}

fn pins_match_snapshot(state_dir: &Path, latest: &Snapshot, daemon_release: &str) -> bool {
    let Some(db) = latest
        .databases
        .iter()
        .find(|record| record.path == "platform.sqlite")
    else {
        return false;
    };
    read_storage_pins(state_dir).is_ok_and(|pins| {
        pins.is_some_and(|pins| {
            pins.snapshot_release == latest.release
                && pins.snapshot_sha256 == db.sha256
                && pins.captured_at == latest.created
                && pins.daemon_release == daemon_release
        })
    })
}

/// Cheap root-updater preflight: a correct pin marker needs no health query
/// or repeated database hashing. Missing, malformed or stale pins do not
/// authorize a repair; the updater must still prove the running lineage.
pub(crate) fn storage_pins_match_retained(
    state_dir: &Path,
    snapshot_dir: &Path,
    expected_snapshot_release: &str,
    daemon_release: &str,
) -> Result<bool> {
    ensure!(
        valid_daemon_release(daemon_release),
        "invalid storage rollback daemon release"
    );
    let latest = retained_snapshot(snapshot_dir, expected_snapshot_release)?;
    Ok(pins_match_snapshot(state_dir, &latest, daemon_release))
}

/// Repair a missing or obsolete marker on an otherwise healthy running release.
/// The updater must first establish current/previous links and the running
/// daemon's ServingWrites lineage under its update lock. This is never a
/// daemon-side read of the root-owned rollback directory. Returns true only
/// when a newly verified marker was published.
pub(crate) fn refresh_bound_storage_pins(
    state_dir: &Path,
    snapshot_dir: &Path,
    expected_snapshot_release: &str,
    daemon_release: &str,
) -> Result<bool> {
    if crate::platform::storage_lifecycle::mode(state_dir)? == "off" {
        return Ok(false);
    }
    ensure!(
        valid_release(expected_snapshot_release) && valid_daemon_release(daemon_release),
        "invalid storage rollback lineage"
    );
    let probation_absent = || -> Result<()> {
        match fs::symlink_metadata(crate::probation::marker_path(state_dir)) {
            Ok(_) => bail!("storage rollback pins held during update probation"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    };
    probation_absent()?;
    let _lock = storage_lock(state_dir, false)?.context("storage rollback lock is held")?;
    probation_absent()?;
    if crate::platform::storage_lifecycle::mode(state_dir)? == "off" {
        return Ok(false);
    }
    let result = (|| -> Result<bool> {
        let latest = retained_snapshot(snapshot_dir, expected_snapshot_release)?;
        if pins_match_snapshot(state_dir, &latest, daemon_release) {
            return Ok(false);
        }

        // A valid marker for the current daemon but the wrong snapshot would
        // otherwise still authorize cleanup. Remove it before expensive work.
        invalidate_storage_pins(state_dir)?;
        let snapshot = verify(snapshot_dir)?;
        ensure!(
            snapshot == latest
                && snapshot == retained_snapshot(snapshot_dir, expected_snapshot_release)?,
            "verified snapshot is no longer the retained rollback snapshot"
        );
        let db = snapshot
            .databases
            .iter()
            .find(|record| record.path == "platform.sqlite")
            .context("verified snapshot has no platform database")?;
        let pins = StoragePins {
            version: 1,
            snapshot_release: snapshot.release.clone(),
            snapshot_sha256: db.sha256.clone(),
            captured_at: snapshot.created,
            daemon_release: daemon_release.into(),
            builds: snapshot_build_keys(&snapshot_dir.join("platform.sqlite"))?,
        };
        probation_absent()?;
        ensure!(
            latest == retained_snapshot(snapshot_dir, expected_snapshot_release)?,
            "retained rollback snapshot changed while reading storage pins"
        );
        if crate::platform::storage_lifecycle::mode(state_dir)? == "off" {
            return Ok(false);
        }
        write_storage_pins(state_dir, &pins)?;
        Ok(true)
    })();
    match result {
        Ok(repaired) => Ok(repaired),
        Err(error) => {
            // Do not leave a stale but daemon-matching marker on any uncertain
            // lineage or a failed rewrite.
            invalidate_storage_pins(state_dir)
                .context("failed to invalidate stale storage rollback pins")?;
            Err(error)
        }
    }
}

fn snapshot_build_keys(path: &Path) -> Result<BTreeSet<String>> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // The old catalog was a table called platform; newer compatible binaries
    // expose platform as a view over platform_catalog. Only fixed paths/queries
    // are used and no credentials or other catalog values are exported.
    let modern: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='platform_catalog' AND type='table')",
        [],
        |r| r.get(0),
    )?;
    let legacy: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='platform' AND type='table')",
        [],
        |r| r.get(0),
    )?;
    let (shape_sql, keys_sql) = if modern {
        (
            "SELECT json_type(data,'$.builds') FROM platform_catalog WHERE id=1",
            "SELECT b.key FROM platform_catalog p,json_each(p.data,'$.builds') b WHERE p.id=1",
        )
    } else if legacy {
        (
            "SELECT json_type(data,'$.builds') FROM platform WHERE id=1",
            "SELECT b.key FROM platform p,json_each(p.data,'$.builds') b WHERE p.id=1",
        )
    } else {
        bail!("verified snapshot has no platform catalog");
    };
    let shape: Option<String> = c.query_row(shape_sql, [], |r| r.get(0))?;
    ensure!(
        shape.as_deref() == Some("object"),
        "invalid snapshot build catalog"
    );
    let mut statement = c.prepare(keys_sql)?;
    let mut result = BTreeSet::new();
    let mut serialized_bound = 0u64;
    for row in statement.query_map([], |r| r.get::<_, String>(0))? {
        let key = row?;
        ensure!(valid_build_key(&key), "invalid snapshot build key");
        serialized_bound += key.len() as u64 + 3; // quotes and delimiter
        ensure!(
            serialized_bound <= MAX_PIN_BYTES,
            "snapshot build catalog exceeds size limit"
        );
        result.insert(key);
    }
    Ok(result)
}

fn refresh_storage_pins(state_dir: &Path, snapshot_dir: &Path, snapshot: &Snapshot) {
    let result = (|| -> Result<()> {
        let db = snapshot
            .databases
            .iter()
            .find(|record| record.path == "platform.sqlite")
            .context("verified snapshot has no platform database")?;
        let pins = StoragePins {
            version: 1,
            snapshot_release: snapshot.release.clone(),
            snapshot_sha256: db.sha256.clone(),
            captured_at: snapshot.created,
            daemon_release: snapshot.release.clone(),
            builds: snapshot_build_keys(&snapshot_dir.join("platform.sqlite"))?,
        };
        write_storage_pins(state_dir, &pins)
    })();
    if let Err(error) = result {
        // Older test/bootstrap snapshots may have no catalog. A verified
        // backup remains valid, but cleanup stays off until pins can be made.
        let _ = invalidate_storage_pins(state_dir);
        tracing::warn!(%error, "could not refresh storage rollback pins; automatic cleanup paused");
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub version: u32,
    pub release: String,
    pub created: u64,
    pub verified: bool,
    pub databases: Vec<FileRecord>,
    pub files: Vec<FileRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRecord {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

pub fn valid_release(value: &str) -> bool {
    value == "bootstrap"
        || (value.len() == 40
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Health checks this marker. It does not open the databases; capture already did.
pub fn record_ok(root: &Path) -> bool {
    if root.join("last-failure.json").is_file() {
        return false;
    }
    let Ok(latest) = read_snapshot(&root.join("latest.json")) else {
        return false;
    };
    if latest.version != 1 || !latest.verified || !valid_release(&latest.release) {
        return false;
    }
    read_snapshot(&root.join(&latest.release).join("snapshot.json")).is_ok_and(|snapshot| {
        snapshot.version == 1 && snapshot.verified && snapshot.release == latest.release
    })
}

pub fn capture(state_dir: &Path, rollback_root: &Path, release: &str) -> Result<Snapshot> {
    let result = capture_inner(state_dir, rollback_root, release);
    if result.is_err() {
        note_failure(rollback_root, release);
    }
    result
}

fn capture_inner(state_dir: &Path, rollback_root: &Path, release: &str) -> Result<Snapshot> {
    ensure!(valid_release(release), "invalid release id for snapshot");
    ensure!(
        state_dir.is_absolute(),
        "platform state directory must be absolute"
    );
    fs::create_dir_all(rollback_root)?;
    fs::set_permissions(rollback_root, fs::Permissions::from_mode(0o700))?;
    let state = state_dir
        .canonicalize()
        .context("platform state directory missing")?;
    let root = rollback_root.canonicalize()?;
    ensure!(
        !root.starts_with(&state) && !state.starts_with(&root),
        "rollback directory must stay outside platform state"
    );
    let storage_guard = snapshot_storage_guard(&state)?;
    // Crash leftovers are removed before the free-space check so a retry can see them gone.
    reap_incomplete(&root)?;
    discard_restore_temps(&state)?;
    let mut payload = 0u64;
    for relative in CAPTURED.iter().chain(PLAIN_FILES) {
        payload = payload.saturating_add(source_bytes(&state.join(relative))?);
    }
    let disk = rustix::fs::statvfs(&root)?;
    let available = disk.f_bavail.saturating_mul(disk.f_frsize);
    let capacity = disk.f_blocks.saturating_mul(disk.f_frsize);
    if !enough_space(available, capacity, payload) {
        return Err(DiskLimit.into());
    }
    let partial = root.join(format!(".partial-{release}"));
    fs::create_dir_all(&partial)?;
    fs::set_permissions(&partial, fs::Permissions::from_mode(0o700))?;
    let snapshot = match (|| -> Result<Snapshot> {
        let mut databases = Vec::new();
        for relative in CAPTURED {
            let source = state.join(relative);
            if !source.exists() {
                continue;
            }
            ensure!(source.is_file(), "database path must be a regular file");
            let dest = partial.join(relative);
            fs::create_dir_all(dest.parent().context("snapshot parent missing")?)?;
            online_backup(&source, &dest)?;
            check_database(&dest)?;
            let rehearsal = partial.join(format!(
                ".{}.restore-verify",
                dest.file_name().and_then(|n| n.to_str()).unwrap_or("db")
            ));
            online_backup(&dest, &rehearsal)?;
            check_database(&rehearsal)?;
            ensure!(
                page_count(&dest)? == page_count(&rehearsal)?
                    && schema_fingerprint(&dest)? == schema_fingerprint(&rehearsal)?,
                "restore rehearsal did not match the snapshot"
            );
            fs::remove_file(&rehearsal)?;
            databases.push(record(relative, &dest)?);
        }
        let mut files = Vec::new();
        for relative in PLAIN_FILES {
            let source = state.join(relative);
            if !source.exists() {
                continue;
            }
            ensure!(source.is_file(), "state file must be a regular file");
            let dest = partial.join(relative);
            copy_file(&source, &dest)?;
            files.push(record(relative, &dest)?);
        }
        let snapshot = Snapshot {
            version: 1,
            release: release.to_owned(),
            created: crate::controller::now(),
            verified: true,
            databases,
            files,
        };
        write_json(&partial.join("snapshot.json"), &snapshot)?;
        File::open(&partial)?.sync_all()?;
        Ok(snapshot)
    })() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let _ = fs::remove_dir_all(&partial);
            return Err(error);
        }
    };
    let final_dir = root.join(release);
    let aside = root.join(format!(".aside-{release}"));
    // Keep the previous verified snapshot until the new directory is in place.
    if final_dir.exists() {
        if aside.exists() {
            remove_tree(&aside)?;
        }
        fs::rename(&final_dir, &aside)?;
    }
    if let Err(error) = fs::rename(&partial, &final_dir) {
        if !final_dir.exists() && aside.exists() {
            let _ = fs::rename(&aside, &final_dir);
        }
        let _ = remove_tree(&partial);
        return Err(error.into());
    }
    if aside.exists() {
        remove_tree(&aside)?;
    }
    prune(&root, release)?;
    write_json(&root.join("latest.json"), &snapshot)?;
    let _ = fs::remove_file(root.join("last-failure.json"));
    File::open(&root)?.sync_all()?;
    let bytes = snapshot
        .databases
        .iter()
        .chain(&snapshot.files)
        .fold(0u64, |total, file| total.saturating_add(file.bytes));
    if storage_guard.is_some() {
        refresh_storage_pins(&state, &final_dir, &snapshot);
    }
    tracing::info!(release, bytes, "pre-update database snapshot verified");
    Ok(snapshot)
}

pub fn verify(snapshot_dir: &Path) -> Result<Snapshot> {
    let snapshot = read_snapshot(&snapshot_dir.join("snapshot.json"))?;
    ensure!(snapshot.version == 1, "unsupported snapshot version");
    ensure!(snapshot.verified, "snapshot was not marked verified");
    ensure!(valid_release(&snapshot.release), "invalid snapshot release");
    ensure!(
        snapshot
            .databases
            .iter()
            .all(|file| allowed_database(&file.path))
            && snapshot.files.iter().all(|file| allowed_file(&file.path)),
        "snapshot contains an unexpected path"
    );
    for file in snapshot.databases.iter().chain(&snapshot.files) {
        let path = snapshot_dir.join(&file.path);
        ensure!(path.is_file(), "snapshot file {} is missing", file.path);
        let (hash, bytes) = sha256_file(&path)?;
        ensure!(
            hash == file.sha256 && bytes == file.bytes,
            "snapshot file {} changed after it was sealed",
            file.path
        );
    }
    for file in &snapshot.databases {
        check_database(&snapshot_dir.join(&file.path))?;
    }
    Ok(snapshot)
}

/// Replace platform databases with a verified snapshot. The caller must stop the
/// controller first; a held `controller.lock` makes that check local as well.
pub fn restore(snapshot_dir: &Path, state_dir: &Path) -> Result<()> {
    let snapshot = verify(snapshot_dir)?;
    ensure!(
        state_dir.is_absolute(),
        "platform state directory must be absolute"
    );
    let state = state_dir
        .canonicalize()
        .context("platform state directory missing")?;
    if snapshot.databases.is_empty() && snapshot.files.is_empty() {
        return Ok(());
    }
    let lock = hold_controller(&state)?;
    let storage_guard = snapshot_storage_guard(&state)?;
    let mut staged = Vec::new();
    let result = (|| -> Result<()> {
        let mut payload = 0u64;
        for file in snapshot.databases.iter().chain(&snapshot.files) {
            payload = payload.saturating_add(file.bytes);
        }
        discard_restore_temps(&state)?;
        let disk = rustix::fs::statvfs(&state)?;
        let available = disk.f_bavail.saturating_mul(disk.f_frsize);
        let capacity = disk.f_blocks.saturating_mul(disk.f_frsize);
        ensure!(
            enough_space(available, capacity, payload),
            "not enough free disk to restore the snapshot beside the live files"
        );
        for file in snapshot.databases.iter().chain(&snapshot.files) {
            let dest = state.join(&file.path);
            ensure!(
                dest.parent()
                    .is_some_and(|parent| parent.starts_with(&state)),
                "snapshot path escapes the state directory"
            );
            if dest
                .symlink_metadata()
                .is_ok_and(|meta| meta.file_type().is_symlink())
            {
                bail!("refusing to restore through a symlink");
            }
            let parent = dest.parent().context("restore parent missing")?;
            fs::create_dir_all(parent)?;
            ensure!(
                parent.symlink_metadata()?.is_dir(),
                "restore parent must be a real directory"
            );
            if parent != state.as_path() {
                let state_owner = state.symlink_metadata()?;
                std::os::unix::fs::chown(parent, Some(state_owner.uid()), Some(state_owner.gid()))?;
            }
            let temp = parent.join(format!(
                ".{}.rollback",
                dest.file_name()
                    .and_then(|name| name.to_str())
                    .context("file name")?
            ));
            if temp.exists() {
                fs::remove_file(&temp)?;
            }
            let source = snapshot_dir.join(&file.path);
            if snapshot.databases.iter().any(|db| db.path == file.path) {
                online_backup(&source, &temp)?;
                check_database(&temp)?;
            } else {
                copy_file(&source, &temp)?;
            }
            let (hash, bytes) = sha256_file(&temp)?;
            ensure!(
                hash == file.sha256 && bytes == file.bytes,
                "restored {} did not match the snapshot",
                file.path
            );
            let owner = ownership(&dest, parent)?;
            std::os::unix::fs::chown(&temp, Some(owner.uid), Some(owner.gid))?;
            fs::set_permissions(&temp, fs::Permissions::from_mode(owner.mode))?;
            File::open(&temp)?.sync_all()?;
            staged.push(Staged {
                temp,
                dest,
                sqlite: allowed_database(&file.path),
            });
        }
        for item in &staged {
            if item.sqlite {
                discard_sidecars(&item.dest)?;
            }
            fs::rename(&item.temp, &item.dest)?;
            if item.sqlite {
                discard_sidecars(&item.dest)?;
                check_database(&item.dest)?;
            }
            if let Some(parent) = item.dest.parent() {
                File::open(parent)?.sync_all()?;
            }
        }
        Ok(())
    })();
    if result.is_err() {
        for item in &staged {
            let _ = fs::remove_file(&item.temp);
        }
    }
    result?;
    if storage_guard.is_some() {
        refresh_storage_pins(&state, snapshot_dir, &snapshot);
    }
    drop(lock);
    tracing::info!(release = %snapshot.release, "restored pre-update database snapshot");
    Ok(())
}

struct Staged {
    temp: PathBuf,
    dest: PathBuf,
    sqlite: bool,
}
struct Owner {
    uid: u32,
    gid: u32,
    mode: u32,
}

fn ownership(dest: &Path, parent: &Path) -> Result<Owner> {
    if dest.exists() {
        let meta = dest.symlink_metadata()?;
        return Ok(Owner {
            uid: meta.uid(),
            gid: meta.gid(),
            mode: meta.mode() & 0o777,
        });
    }
    let meta = parent.symlink_metadata()?;
    Ok(Owner {
        uid: meta.uid(),
        gid: meta.gid(),
        mode: 0o600,
    })
}

fn hold_controller(state_dir: &Path) -> Result<Option<File>> {
    let path = state_dir.join("controller.lock");
    if !path.exists() {
        return Ok(None);
    }
    ensure!(
        path.symlink_metadata()?.is_file(),
        "controller lock must be a regular file"
    );
    let file = OpenOptions::new().read(true).write(true).open(&path)?;
    file.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => {
            anyhow::anyhow!("controller is still running; stop infuser.service before restoring")
        }
        std::fs::TryLockError::Error(error) => error.into(),
    })?;
    Ok(Some(file))
}

fn prune(root: &Path, keep: &str) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == keep || name.starts_with('.') {
            continue;
        }
        if entry.file_type()?.is_dir() && valid_release(&name) {
            remove_tree(&entry.path())?;
        }
    }
    Ok(())
}

/// Drop crash leftovers. A half-published snapshot is put back; it is not deleted
/// until a newer verified copy has replaced it.
fn reap_incomplete(root: &Path) -> Result<()> {
    if !root.exists() {
        return Ok(());
    }
    let names = fs::read_dir(root)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    for name in names {
        let text = name.to_string_lossy();
        if text == "latest.json" || text == "last-failure.json" {
            continue;
        }
        let path = root.join(&name);
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if let Some(release) = text.strip_prefix(".aside-") {
            let published = root.join(release);
            if meta.is_dir()
                && !meta.file_type().is_symlink()
                && valid_release(release)
                && !published.exists()
            {
                fs::rename(&path, published)?;
            } else {
                remove_tree(&path)?;
            }
            continue;
        }
        if text.starts_with(".partial-") || meta.file_type().is_symlink() || meta.is_file() {
            remove_tree(&path)?;
        }
    }
    Ok(())
}

fn discard_restore_temps(state: &Path) -> Result<()> {
    for relative in RESTORABLE.iter().chain(PLAIN_FILES) {
        let dest = state.join(relative);
        let Some(name) = dest.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(parent) = dest.parent() else {
            continue;
        };
        let temp = parent.join(format!(".{name}.rollback"));
        if temp.symlink_metadata().is_ok() {
            remove_tree(&temp)?;
        }
        for suffix in ["-wal", "-shm"] {
            let sidecar = sidecar(&temp, suffix);
            if sidecar.symlink_metadata().is_ok() {
                remove_tree(&sidecar)?;
            }
        }
    }
    Ok(())
}

fn remove_tree(path: &Path) -> Result<()> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)?;
    } else if meta.is_dir() {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

/// Raised when a snapshot or its restore rehearsal would leave the filesystem too full.
#[derive(Debug)]
pub struct DiskLimit;

impl std::fmt::Display for DiskLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "not enough free disk for a pre-update snapshot; current release left unchanged",
        )
    }
}

impl std::error::Error for DiskLimit {}

/// Bytes that must remain after a two-copy snapshot: at least 1 GiB, or 5% of the filesystem.
fn minimum_free(capacity: u64) -> u64 {
    GIB.max(capacity.saturating_mul(5) / 100)
}

fn enough_space(available: u64, capacity: u64, payload: u64) -> bool {
    available
        >= payload
            .saturating_mul(2)
            .saturating_add(minimum_free(capacity))
}

fn note_failure(root: &Path, release: &str) {
    let _ = fs::create_dir_all(root);
    let _ = write_json(
        &root.join("last-failure.json"),
        &serde_json::json!({
            "at": crate::controller::now(),
            "release": release,
        }),
    );
}

fn allowed_database(path: &str) -> bool {
    RESTORABLE.contains(&path)
}
fn allowed_file(path: &str) -> bool {
    PLAIN_FILES.contains(&path)
}

fn source_bytes(path: &Path) -> Result<u64> {
    if !path.exists() {
        return Ok(0);
    }
    ensure!(path.is_file(), "snapshot source must be a regular file");
    let mut total = path.metadata()?.len();
    for suffix in ["-wal", "-shm"] {
        let sidecar = sidecar(path, suffix);
        if sidecar.is_file() {
            total = total.saturating_add(sidecar.metadata()?.len());
        }
    }
    Ok(total)
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn discard_sidecars(db: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm"] {
        let path = sidecar(db, suffix);
        if !path.exists() {
            continue;
        }
        ensure!(
            path.symlink_metadata()?.is_file(),
            "refusing to delete a sqlite sidecar that is not a regular file"
        );
        fs::remove_file(path)?;
    }
    Ok(())
}

fn online_backup(source: &Path, dest: &Path) -> Result<()> {
    if dest.exists() {
        fs::remove_file(dest)?;
    }
    discard_sidecars(dest)?;
    let src = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    src.busy_timeout(Duration::from_secs(30))?;
    src.backup("main", dest, None::<fn(rusqlite::backup::Progress)>)
        .with_context(|| format!("online backup of {} failed", source.display()))?;
    fs::set_permissions(dest, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn check_database(path: &Path) -> Result<()> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let message: String =
        connection.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    ensure!(message == "ok", "database snapshot failed integrity check");
    Ok(())
}

fn page_count(path: &Path) -> Result<i64> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(connection.query_row("PRAGMA page_count", [], |row| row.get(0))?)
}

fn schema_fingerprint(path: &Path) -> Result<String> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement = connection.prepare("SELECT sql FROM sqlite_master ORDER BY sql")?;
    let mut hasher = Sha256::new();
    let rows = statement.query_map([], |row| row.get::<_, Option<String>>(0))?;
    for row in rows {
        hasher.update(row?.unwrap_or_default().as_bytes());
        hasher.update([0]);
    }
    Ok(hex(&hasher.finalize()))
}

fn copy_file(source: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut input = File::open(source)?;
    let mut output = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(dest)?;
    let mut buffer = [0; 65536];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n])?;
    }
    output.sync_all()?;
    Ok(())
}

fn record(relative: &str, path: &Path) -> Result<FileRecord> {
    let (sha256, bytes) = sha256_file(path)?;
    Ok(FileRecord {
        path: relative.to_owned(),
        sha256,
        bytes,
    })
}

fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        bytes += u64::try_from(n)?;
    }
    Ok((hex(&hasher.finalize()), bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_snapshot(path: &Path) -> Result<Snapshot> {
    Ok(serde_json::from_slice(&fs::read(path).with_context(
        || format!("snapshot record {} is missing", path.display()),
    )?)?)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    crate::private_file::replace(path, &serde_json::to_vec(value)?)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn row(path: &Path, value: &str) -> Result<i64> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(
            connection.query_row("SELECT COUNT(*) FROM marker WHERE v=?1", [value], |row| {
                row.get(0)
            })?,
        )
    }

    #[test]
    fn online_backup_keeps_committed_wal_rows_and_restore_drops_later_ones() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        let captures = state.join("publish-captures");
        fs::create_dir_all(&captures)?;
        let db = state.join("platform.sqlite");
        let requests = captures.join("requests.sqlite");
        let live = Connection::open(&db)?;
        live.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE marker(v TEXT);
             INSERT INTO marker VALUES('base');
             PRAGMA wal_checkpoint(TRUNCATE);
             INSERT INTO marker VALUES('after');",
        )?;
        let wal = sidecar(&db, "-wal");
        assert!(
            wal.metadata()?.len() > 0,
            "the committed row must sit in the WAL"
        );
        let naive = dir.path().join("naive.sqlite");
        fs::copy(&db, &naive)?;
        assert_eq!(
            row(&naive, "after")?,
            0,
            "copying the main file misses the live WAL"
        );
        Connection::open(&requests)?
            .execute_batch("CREATE TABLE marker(v TEXT); INSERT INTO marker VALUES('capture');")?;
        fs::write(state.join("state.json"), br#"{"marker":"keep"}"#)?;
        fs::set_permissions(&db, fs::Permissions::from_mode(0o640))?;

        live.execute("BEGIN IMMEDIATE", [])?;
        live.execute("INSERT INTO marker VALUES('uncommitted')", [])?;
        let root = dir.path().join("rollback");
        let release = "a".repeat(40);
        let snapshot = capture(&state, &root, &release)?;
        assert!(snapshot.verified);
        assert_eq!(snapshot.databases.len(), 1);
        assert!(
            !root
                .join(&release)
                .join("publish-captures/requests.sqlite")
                .exists()
        );
        assert_eq!(snapshot.files.len(), 1);
        let saved = root.join(&release).join("platform.sqlite");
        assert_eq!(row(&saved, "after")?, 1);
        assert_eq!(row(&saved, "uncommitted")?, 0);
        assert_eq!(row(&saved, "base")?, 1);
        check_database(&saved)?;
        live.execute("ROLLBACK", [])?;
        let older = "b".repeat(40);
        fs::create_dir(root.join(&older))?;
        capture(&state, &root, &release)?;
        assert!(
            !root.join(&older).exists(),
            "only the outgoing release is retained"
        );
        assert!(record_ok(&root));
        live.execute("INSERT INTO marker VALUES('later')", [])?;
        assert!(
            wal.metadata()?.len() > 0,
            "the post-snapshot commit is in the live WAL"
        );
        fs::write(state.join("state.json"), br#"{"marker":"lose"}"#)?;
        drop(live);
        fs::write(&wal, b"stale-wal")?;

        fs::set_permissions(&db, fs::Permissions::from_mode(0o600))?;
        let lock = state.join("controller.lock");
        File::create(&lock)?;
        let held = OpenOptions::new().read(true).write(true).open(&lock)?;
        held.try_lock()?;
        assert!(restore(&root.join(&release), &state).is_err());
        drop(held);

        Connection::open(&requests)?.execute("INSERT INTO marker VALUES('newer capture')", [])?;
        restore(&root.join(&release), &state)?;
        assert_eq!(row(&requests, "newer capture")?, 1);
        if wal.exists() {
            assert_ne!(fs::read(&wal)?, b"stale-wal");
        }
        assert_eq!(row(&db, "later")?, 0);
        assert_eq!(row(&db, "after")?, 1);
        assert_eq!(row(&requests, "capture")?, 1);
        assert_eq!(fs::read(state.join("state.json"))?, br#"{"marker":"keep"}"#);
        assert_eq!(db.metadata()?.permissions().mode() & 0o777, 0o600);
        // Recreate the older manifest with both databases and restore it with this updater.
        let dir = root.join(&release);
        let relative = "publish-captures/requests.sqlite";
        let dest = dir.join(relative);
        fs::create_dir_all(dest.parent().unwrap())?;
        online_backup(&requests, &dest)?;
        let mut legacy = read_snapshot(&dir.join("snapshot.json"))?;
        legacy.databases.push(record(relative, &dest)?);
        write_json(&dir.join("snapshot.json"), &legacy)?;
        Connection::open(&requests)?.execute("DELETE FROM marker", [])?;
        restore(&dir, &state)?;
        assert_eq!(row(&requests, "newer capture")?, 1);
        let linked = state.join("platform.sqlite.link");
        std::os::unix::fs::symlink(&db, &linked)?;
        // A tampered manifest must not be able to name a new destination.
        let mut forged = read_snapshot(&root.join(&release).join("snapshot.json"))?;
        forged.databases[0].path = "platform.sqlite.link".into();
        write_json(&root.join(&release).join("snapshot.json"), &forged)?;
        assert!(verify(&root.join(&release)).is_err());
        Ok(())
    }

    #[test]
    fn storage_pins_track_exact_snapshot_and_incoming_release() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        fs::write(state.join("storage-cleanup.mode"), "report\n")?;
        let db = state.join("platform.sqlite");
        let release = "a".repeat(40);
        let incoming = "b".repeat(40);
        let root = dir.path().join("rollback");
        let live = Connection::open(&db)?;
        live.execute_batch(
            "CREATE TABLE platform_catalog(id INTEGER PRIMARY KEY,data TEXT NOT NULL);
             INSERT INTO platform_catalog VALUES(1,'{\"builds\":{\"game/first\":{}}}');",
        )?;
        assert!(storage_pins(&state, &release).is_err());
        // Binding before the first snapshot must not manufacture an empty marker.
        bind_storage_pins(&state, &incoming)?;
        assert!(!state.join(STORAGE_PINS).exists());
        let held = storage_lock(&state, true)?.context("storage lock missing")?;
        assert!(storage_lock(&state, false)?.is_none());
        drop(held);

        let snapshot = capture(&state, &root, &release)?;
        let expected = BTreeSet::from(["game/first".to_owned()]);
        assert_eq!(storage_pins(&state, &release)?, expected);
        let marker = read_storage_pins(&state)?.context("pins missing")?;
        assert_eq!(marker.snapshot_sha256, snapshot.databases[0].sha256);
        assert_eq!(
            fs::metadata(state.join(STORAGE_PINS))?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(state.join(STORAGE_LOCK))?.permissions().mode() & 0o777,
            0o600
        );
        live.execute(
            "UPDATE platform_catalog SET data=?1 WHERE id=1",
            [r#"{"builds":{"game/second":{}}}"#],
        )?;
        assert!(storage_pins(&state, &incoming).is_err());
        bind_storage_pins(&state, &incoming)?;
        assert!(storage_pins(&state, &release).is_err());
        assert_eq!(storage_pins(&state, &incoming)?, expected);
        drop(live);
        restore(&root.join(&release), &state)?;
        assert!(storage_pins(&state, &incoming).is_err());
        assert_eq!(storage_pins(&state, &release)?, expected);
        assert_eq!(snapshot_build_keys(&db)?, expected);
        Ok(())
    }

    #[test]
    fn storage_pins_legacy_catalog_and_invalid_marker_fail_closed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        fs::write(state.join("storage-cleanup.mode"), "report\n")?;
        let db = state.join("platform.sqlite");
        let root = dir.path().join("rollback");
        let release = "a".repeat(40);
        let c = Connection::open(&db)?;
        c.execute_batch(
            "CREATE TABLE platform(id INTEGER PRIMARY KEY,data TEXT NOT NULL);
             INSERT INTO platform VALUES(1,'{\"builds\":{\"game/legacy\":{}}}');",
        )?;
        capture(&state, &root, &release)?;
        assert_eq!(
            storage_pins(&state, &release)?,
            BTreeSet::from(["game/legacy".to_owned()])
        );
        let mut marker = read_storage_pins(&state)?.context("pins missing")?;
        marker.builds.insert("../invalid".into());
        fs::write(state.join(STORAGE_PINS), serde_json::to_vec(&marker)?)?;
        assert!(storage_pins(&state, &release).is_err());
        assert!(bind_storage_pins(&state, &release).is_err());

        // A failed replacement attempt cannot leave the old valid pins active.
        drop(c);
        fs::write(&db, b"not a database")?;
        assert!(capture(&state, &root, &release).is_err());
        assert!(!state.join(STORAGE_PINS).exists());
        Ok(())
    }

    #[test]
    fn storage_lock_contention_does_not_hold_snapshot_or_restore() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        let root = dir.path().join("rollback");
        let release = "a".repeat(40);
        let db = Connection::open(state.join("platform.sqlite"))?;
        db.execute_batch(
            "CREATE TABLE platform_catalog(id INTEGER PRIMARY KEY,data TEXT NOT NULL);
             INSERT INTO platform_catalog VALUES(1,'{\"builds\":{}}');",
        )?;
        capture(&state, &root, &release)?;
        assert!(!state.join(STORAGE_LOCK).exists());
        fs::write(state.join("storage-cleanup.mode"), "delete\n")?;
        capture(&state, &root, &release)?;
        assert!(storage_pins(&state, &release).is_ok());
        let held = storage_lock(&state, false)?.context("storage lock missing")?;
        let start = std::time::Instant::now();
        capture(&state, &root, &release)?;
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(storage_pins(&state, &release).is_err());
        drop(db);
        let start = std::time::Instant::now();
        restore(&root.join(&release), &state)?;
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(storage_pins(&state, &release).is_err());
        drop(held);
        Ok(())
    }

    #[test]
    fn storage_restore_replaces_current_schema_with_verified_legacy_catalog() -> Result<()> {
        use crate::platform::{Build, Data, Database};

        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        fs::write(state.join("storage-cleanup.mode"), "report\n")?;
        let db_path = state.join("platform.sqlite");
        let root = dir.path().join("rollback");
        let release = "a".repeat(40);
        let build = Build {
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
            ready: false,
            created: 123,
            files: Default::default(),
        };
        let mut legacy = Data::default();
        legacy.builds.insert("game/legacy".into(), build.clone());
        let c = Connection::open(&db_path)?;
        c.execute_batch(
            "CREATE TABLE platform(id INTEGER PRIMARY KEY CHECK(id=1),data TEXT NOT NULL);",
        )?;
        c.execute(
            "INSERT INTO platform VALUES(1,?1)",
            [serde_json::to_string(&legacy)?],
        )?;
        drop(c);
        let snapshot = capture(&state, &root, &release)?;
        let expected = BTreeSet::from(["game/legacy".to_owned()]);
        assert_eq!(storage_pins(&state, &release)?, expected);

        // Run the real current Database::open migration and a later catalog
        // edit, not merely a mock of the destination schema.
        let db = Database::open(&state)?;
        db.edit(|data| {
            data.builds.insert("game/new".into(), build);
            Ok(())
        })?;
        let kind: String = db.connection.lock().unwrap().query_row(
            "SELECT type FROM sqlite_master WHERE name='platform'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(kind, "view");
        assert!(snapshot_build_keys(&db_path)?.contains("game/new"));
        drop(db);

        restore(&root.join(&release), &state)?;
        let c = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let kind: String = c.query_row(
            "SELECT type FROM sqlite_master WHERE name='platform'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(kind, "table");
        let modern: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='platform_catalog')",
            [],
            |r| r.get(0),
        )?;
        assert!(!modern);
        assert_eq!(snapshot_build_keys(&db_path)?, expected);
        assert_eq!(storage_pins(&state, &release)?, expected);
        let pins = read_storage_pins(&state)?.context("restored pins missing")?;
        assert_eq!(pins.snapshot_sha256, snapshot.databases[0].sha256);
        assert_eq!(pins.captured_at, snapshot.created);
        Ok(())
    }

    #[test]
    fn repairs_retained_pins_only_after_verifying_snapshot_lineage() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        let root = dir.path().join("rollback");
        let outgoing = "a".repeat(40);
        let incoming = "b".repeat(40);
        let snapshot_dir = root.join(&outgoing);
        // Off mode needs neither a lock nor a rollback snapshot.
        assert!(!refresh_bound_storage_pins(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);
        assert!(!state.join(STORAGE_LOCK).exists());
        fs::write(state.join("storage-cleanup.mode"), "report\n")?;
        let db = Connection::open(state.join("platform.sqlite"))?;
        db.execute_batch(
            "CREATE TABLE platform_catalog(id INTEGER PRIMARY KEY,data TEXT NOT NULL);
             INSERT INTO platform_catalog VALUES(1,'{\"builds\":{\"game/one\":{}}}');",
        )?;
        capture(&state, &root, &outgoing)?;
        assert!(!storage_pins_match_retained(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);

        fs::write(crate::probation::marker_path(&state), "malformed marker")?;
        assert!(refresh_bound_storage_pins(&state, &snapshot_dir, &outgoing, &incoming).is_err());
        fs::remove_file(crate::probation::marker_path(&state))?;
        let lock = storage_lock(&state, false)?.context("storage lock missing")?;
        assert!(refresh_bound_storage_pins(&state, &snapshot_dir, &outgoing, &incoming).is_err());
        drop(lock);

        assert!(refresh_bound_storage_pins(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);
        assert!(storage_pins_match_retained(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);
        assert!(!refresh_bound_storage_pins(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);
        let expected = BTreeSet::from(["game/one".to_owned()]);
        assert_eq!(storage_pins(&state, &incoming)?, expected);

        // A newer capture can retain the same release name. The sealed digest,
        // not just the release name or second-resolution time, identifies it.
        let stale = read_storage_pins(&state)?.context("pins missing")?;
        db.execute(
            "UPDATE platform_catalog SET data=?1 WHERE id=1",
            [r#"{"builds":{"game/two":{}}}"#],
        )?;
        let newer = capture(&state, &root, &outgoing)?;
        assert_ne!(newer.databases[0].sha256, stale.snapshot_sha256);
        write_storage_pins(&state, &stale)?;
        assert!(!storage_pins_match_retained(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);
        assert!(refresh_bound_storage_pins(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);
        assert_eq!(
            storage_pins(&state, &incoming)?,
            BTreeSet::from(["game/two".to_owned()])
        );
        let mut wrong = newer;
        wrong.created += 1;
        write_json(&root.join("latest.json"), &wrong)?;
        assert!(storage_pins_match_retained(&state, &snapshot_dir, &outgoing, &incoming).is_err());
        assert!(refresh_bound_storage_pins(&state, &snapshot_dir, &outgoing, &incoming).is_err());
        assert!(storage_pins(&state, &incoming).is_err());
        Ok(())
    }

    #[test]
    fn missing_pins_require_full_snapshot_checksum_verification() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        fs::write(state.join("storage-cleanup.mode"), "report\n")?;
        let root = dir.path().join("rollback");
        let outgoing = "a".repeat(40);
        let incoming = "b".repeat(40);
        let snapshot_dir = root.join(&outgoing);
        let db = Connection::open(state.join("platform.sqlite"))?;
        db.execute_batch(
            "CREATE TABLE platform_catalog(id INTEGER PRIMARY KEY,data TEXT NOT NULL);
             INSERT INTO platform_catalog VALUES(1,'{\"builds\":{}}');",
        )?;
        capture(&state, &root, &outgoing)?;
        invalidate_storage_pins(&state)?;
        assert!(!storage_pins_match_retained(
            &state,
            &snapshot_dir,
            &outgoing,
            &incoming
        )?);
        fs::write(snapshot_dir.join("platform.sqlite"), b"corrupt")?;
        assert!(refresh_bound_storage_pins(&state, &snapshot_dir, &outgoing, &incoming).is_err());
        assert!(!state.join(STORAGE_PINS).exists());
        Ok(())
    }

    #[test]
    fn free_space_floor_is_one_gib_or_five_percent() {
        let vm = 47 * GIB;
        let floor = minimum_free(vm);
        assert_eq!(floor, vm * 5 / 100);
        assert!(floor > GIB);
        let payload = 3 * GIB;
        assert!(!enough_space(floor + payload * 2 - 1, vm, payload));
        assert!(enough_space(floor + payload * 2, vm, payload));
        // On a small filesystem the 1 GiB floor is the larger requirement.
        let small = 8 * GIB;
        assert_eq!(minimum_free(small), GIB);
        assert!(!enough_space(GIB + 4, small, 3));
        assert!(enough_space(GIB + 6, small, 3));
    }

    #[test]
    fn interrupted_snapshot_is_removed_without_dropping_the_verified_copy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        let db = state.join("platform.sqlite");
        Connection::open(&db)?
            .execute_batch("CREATE TABLE marker(v TEXT); INSERT INTO marker VALUES('good');")?;
        let root = dir.path().join("rollback");
        let release = "a".repeat(40);
        let other = "b".repeat(40);
        capture(&state, &root, &release)?;
        // Crash after the verified copy was moved aside and a partial write was left behind.
        fs::rename(root.join(&release), root.join(format!(".aside-{release}")))?;
        let partial = root.join(format!(".partial-{other}"));
        fs::create_dir(&partial)?;
        fs::write(partial.join("junk"), vec![7u8; 4096])?;
        fs::write(root.join(".tmp-crash"), b"temp")?;
        fs::write(state.join(".platform.sqlite.rollback"), b"restore-temp")?;
        fs::create_dir(root.join(&other))?;
        fs::write(root.join(&other).join("blob"), b"previous-generation")?;
        fs::write(&db, b"not a database")?;
        let error = capture(&state, &root, &release).unwrap_err();
        assert!(!error.is::<DiskLimit>());
        assert!(!partial.exists());
        assert!(!root.join(".tmp-crash").exists());
        assert!(!root.join(format!(".aside-{release}")).exists());
        assert!(!state.join(".platform.sqlite.rollback").exists());
        assert_eq!(
            row(&root.join(&release).join("platform.sqlite"), "good")?,
            1,
            "the verified snapshot is restored from the interrupted publish"
        );
        assert!(
            root.join(&other).join("blob").is_file(),
            "an older generation stays until the replacement verifies"
        );
        fs::remove_file(&db)?;
        Connection::open(&db)?
            .execute_batch("CREATE TABLE marker(v TEXT); INSERT INTO marker VALUES('next');")?;
        capture(&state, &root, &other)?;
        let mut generations = fs::read_dir(&root)?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<std::io::Result<Vec<_>>>()?;
        generations.retain(|name| valid_release(name));
        generations.sort();
        assert_eq!(generations, vec![other.clone()]);
        assert!(!root.join(&release).exists());
        assert!(!root.join(format!(".aside-{other}")).exists());
        assert!(!root.join(format!(".partial-{other}")).exists());
        Ok(())
    }

    #[test]
    fn failed_capture_keeps_the_previous_snapshot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        fs::create_dir(&state)?;
        let db = state.join("platform.sqlite");
        Connection::open(&db)?
            .execute_batch("CREATE TABLE marker(v TEXT); INSERT INTO marker VALUES('good');")?;
        let root = dir.path().join("rollback");
        let release = "c".repeat(40);
        capture(&state, &root, &release)?;
        fs::write(&db, b"not a database")?;
        assert!(capture(&state, &root, &release).is_err());
        assert_eq!(
            row(&root.join(&release).join("platform.sqlite"), "good")?,
            1
        );
        assert!(root.join("last-failure.json").is_file());
        assert!(!record_ok(&root));
        Ok(())
    }
}
