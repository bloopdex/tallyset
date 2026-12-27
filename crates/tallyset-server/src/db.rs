//! SQLite storage: connection setup, forward-only migrations with a pre-migration backup.
//!
//! One connection behind a mutex, used from blocking tasks. Writes run in `BEGIN IMMEDIATE`
//! transactions. Immutable tables (`versions`, `schema_versions`, `audit_events`,
//! `adoption_events`) are never updated or deleted: `tests/immutability.rs` enforces it by reading
//! this crate's source.

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Ordered migrations. Never edit a released entry; append a new one.
const MIGRATIONS: &[&str] = &[
    include_str!("migrations/0001_initial.sql"),
    include_str!("migrations/0002_rollouts.sql"),
    include_str!("migrations/0003_retention.sql"),
];

pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
    pub path: PathBuf,
}

#[derive(Debug)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError(e.to_string())
    }
}

impl Db {
    /// Open (creating if needed) `tallyset.db` in `dir`, and migrate it.
    pub fn open(dir: &Path) -> Result<Db, DbError> {
        Self::open_with(dir, MIGRATIONS)
    }

    fn open_with(dir: &Path, migrations: &[&str]) -> Result<Db, DbError> {
        std::fs::create_dir_all(dir).map_err(|e| DbError(format!("cannot create {}: {e}", dir.display())))?;
        restrict_dir(dir);
        let path = dir.join("tallyset.db");
        let existed = path.exists();
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;")?;
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(DbError(format!(
                "{} failed its integrity check ({check}); restore it from a backup (docs/operations.md)",
                path.display()
            )));
        }
        let db = Db { conn: Arc::new(Mutex::new(conn)), path };
        db.migrate(existed, migrations)?;
        Ok(db)
    }

    fn migrate(&self, existed: bool, migrations: &[&str]) -> Result<(), DbError> {
        let target = migrations.len() as i64;
        let mut conn = self.conn.lock().expect("db mutex");
        let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if current > target {
            return Err(DbError(format!(
                "the database is at schema {current}, newer than this binary supports ({target}); \
                 run a newer Tallyset or restore a backup"
            )));
        }
        if current == target {
            return Ok(());
        }
        if existed && current > 0 {
            // Timestamped, so a retry after a failed migration does not trip over the first attempt's copy.
            let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%.6fZ");
            let backup = self.path.with_extension(format!("db.pre-migration-{current}-{stamp}"));
            conn.execute("VACUUM INTO ?1", [backup.to_string_lossy()])?;
            tracing::info!(backup = %backup.display(), from = current, to = target, "database backed up before migration");
        }
        // Each migration commits alone: a failure leaves the database at the last good version.
        for (i, sql) in migrations.iter().enumerate().skip(current as usize) {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(sql).map_err(|e| DbError(format!("migration {} failed: {e}", i + 1)))?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Run `f` with the connection on a blocking thread.
    pub async fn call<T, F>(&self, f: F) -> T
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> T + Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || f(&mut conn.lock().expect("db mutex"))).await.expect("database task panicked")
    }

    /// Run `f` inside an immediate (write-locking) transaction, committing on `Ok`.
    pub async fn write<T, E, F>(&self, f: F) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<rusqlite::Error> + Send + 'static,
        F: FnOnce(&Transaction) -> Result<T, E> + Send + 'static,
    {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        })
        .await
    }

    /// Synchronous access, for the admin commands that run without a server.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> T) -> T {
        f(&mut self.conn.lock().expect("db mutex"))
    }

    /// A consistent copy of the database (SQLite `VACUUM INTO`), checked after writing.
    pub fn backup_to(&self, dest: &Path) -> Result<Summary, DbError> {
        // It holds password and token hashes: created readable by the owner only, whatever the umask,
        // before any byte is written. SQLite's VACUUM INTO accepts an existing empty file.
        let mut file = std::fs::OpenOptions::new();
        file.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
        file.open(dest).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => DbError(format!("{} already exists; refusing to overwrite it", dest.display())),
            _ => DbError(format!("cannot create {}: {e}", dest.display())),
        })?;
        if let Err(e) = self.with(|c| c.execute("VACUUM INTO ?1", [dest.to_string_lossy()])) {
            let _ = std::fs::remove_file(dest);
            return Err(e.into());
        }
        verify(dest)
    }
}

/// What a database file holds; returned once it passed a full integrity check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub schema_version: i64,
    pub projects: i64,
    pub versions: i64,
    pub consumers: i64,
    pub audit_events: i64,
}

/// Check a database file without changing it: full integrity check and a known schema version.
pub fn verify(file: &Path) -> Result<Summary, DbError> {
    let c = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| DbError(format!("cannot open {}: {e}", file.display())))?;
    let check: String = c
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| DbError(format!("{} is not a Tallyset database: {e}", file.display())))?;
    if check != "ok" {
        return Err(DbError(format!("{} failed its integrity check ({check})", file.display())));
    }
    let schema_version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !(1..=SCHEMA_VERSION).contains(&schema_version) {
        return Err(DbError(format!("{} is at schema {schema_version}; this binary supports 1 to {SCHEMA_VERSION}", file.display())));
    }
    // History stays append-only only while its triggers do: every one the migrations created must be
    // there, exactly as they wrote it.
    let sql = MIGRATIONS[..schema_version as usize].concat();
    let triggers: Vec<(String, String)> = c
        .prepare("SELECT name, sql FROM sqlite_master WHERE type = 'trigger'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let expected = sql.split("CREATE TRIGGER ").skip(1).filter_map(|s| s.split_whitespace().next());
    for name in expected {
        if !triggers.iter().any(|(n, body)| n == name && sql.contains(body.as_str())) {
            return Err(DbError(format!("{}: trigger {name} is missing or altered; history would not be protected", file.display())));
        }
    }
    let count = |t: &str| c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0));
    Ok(Summary {
        schema_version,
        projects: count("projects")?,
        versions: count("versions")?,
        consumers: count("consumers")?,
        audit_events: count("audit_events")?,
    })
}

/// Exclusive use of a data directory: one server, or one restore, at a time. Released on drop.
pub struct DataLock(#[allow(dead_code)] std::fs::File);

pub fn lock(dir: &Path) -> Result<DataLock, DbError> {
    std::fs::create_dir_all(dir).map_err(|e| DbError(format!("cannot create {}: {e}", dir.display())))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("tallyset.lock"))
        .map_err(|e| DbError(format!("cannot open the lock file in {}: {e}", dir.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(DataLock(file)),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(DbError(format!("{} is in use by another Tallyset server or restore; stop it first", dir.display())))
        }
        Err(std::fs::TryLockError::Error(e)) => Err(DbError(format!("cannot lock {}: {e}", dir.display()))),
    }
}

/// Replace the database in `dir` with the backup `from`, after verifying it. The current database
/// is kept beside it as `tallyset.before-restore-<time>.db`. The server must be stopped.
pub fn restore(dir: &Path, from: &Path) -> Result<(Summary, Option<PathBuf>), DbError> {
    let _lock = lock(dir)?;
    verify(from)?;
    let db = dir.join("tallyset.db");
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%.6fZ").to_string();
    let aside = dir.join(format!("tallyset.before-restore-{stamp}.db"));
    let moved = db.exists();
    // SQLite pairs a database with `<name>-wal` and `<name>-shm`: move all three together.
    let pairs: Vec<(PathBuf, PathBuf)> = ["", "-wal", "-shm"]
        .iter()
        .map(|s| (PathBuf::from(format!("{}{s}", db.display())), PathBuf::from(format!("{}{s}", aside.display()))))
        .filter(|(from, _)| from.exists())
        .collect();
    for (i, (a, b)) in pairs.iter().enumerate() {
        if let Err(e) = std::fs::rename(a, b) {
            // Put back what was already moved, so the directory is as it was.
            for (a, b) in &pairs[..i] {
                let _ = std::fs::rename(b, a);
            }
            return Err(DbError(format!("cannot move {} aside: {e}; nothing was changed", a.display())));
        }
    }
    let result = std::fs::copy(from, &db)
        .map_err(|e| DbError(format!("cannot copy {}: {e}", from.display())))
        .and_then(|_| Db::open(dir))
        .and_then(|_| verify(&db));
    match result {
        Ok(summary) => Ok((summary, moved.then_some(aside))),
        Err(e) => {
            // Put the previous database back, without anything the failed attempt left beside it.
            for s in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{s}", db.display()));
            }
            for (a, b) in &pairs {
                let _ = std::fs::rename(b, a);
            }
            Err(e)
        }
    }
}

#[cfg(unix)]
fn restrict_dir(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_dir(_: &Path) {}

/// Fixed-width UTC timestamp (microseconds), so stored times compare correctly as strings.
pub fn ts(t: jiff::Timestamp) -> String {
    format!("{t:.6}")
}

pub fn now() -> String {
    ts(jiff::Timestamp::now())
}

/// The time `d` ago, as [`ts`].
pub fn ago(d: std::time::Duration) -> String {
    ts(jiff::Timestamp::now() - jiff::SignedDuration::try_from(d).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_fixed_width_and_sort_as_strings() {
        let t = |s: &str| ts(s.parse().unwrap());
        assert_eq!(t("2026-01-01T00:00:05Z"), "2026-01-01T00:00:05.000000Z");
        assert!(t("2026-01-01T00:00:05Z") < t("2026-01-01T00:00:05.3Z"));
        assert_eq!(now().len(), 27);
    }

    #[test]
    fn migrates_once_and_refuses_newer_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let v: i64 = db.with(|c| c.query_row("PRAGMA user_version", [], |r| r.get(0))).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        drop(db);
        Db::open(dir.path()).unwrap();
        let c = Connection::open(dir.path().join("tallyset.db")).unwrap();
        c.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
        drop(c);
        let err = Db::open(dir.path()).err().unwrap();
        assert!(err.0.contains("newer than this binary"), "{err}");
    }

    #[test]
    fn corrupt_file_is_refused_with_guidance() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tallyset.db"), b"this is not a database, just garbage bytes......").unwrap();
        let err = Db::open(dir.path()).err().unwrap();
        assert!(!err.0.is_empty());
    }

    #[test]
    fn backup_refuses_to_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let dest = dir.path().join("copy.db");
        db.backup_to(&dest).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let err = db.backup_to(&dest).err().unwrap();
        assert!(err.0.contains("already exists"), "{}", err.0);
        assert!(verify(&dest).is_ok(), "the refused second backup left the first intact");
        Db::open(&dir.path().join("restored")).unwrap();
    }

    fn add_project(db: &Db, slug: &str) {
        db.with(|c| c.execute("INSERT INTO projects (slug, name, created_at) VALUES (?1, ?1, 't')", [slug])).unwrap();
    }

    fn projects(db: &Db) -> Vec<String> {
        db.with(|c| {
            c.prepare("SELECT slug FROM projects ORDER BY slug").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        })
    }

    #[test]
    fn upgrading_backs_up_first_and_keeps_data() {
        let dir = tempfile::tempdir().unwrap();
        let v1 = Db::open_with(dir.path(), &MIGRATIONS[..1]).unwrap();
        add_project(&v1, "kept");
        drop(v1);
        let next = [MIGRATIONS[0], "ALTER TABLE projects ADD COLUMN note TEXT;"];
        let v2 = Db::open_with(dir.path(), &next).unwrap();
        assert_eq!(projects(&v2), ["kept"]);
        assert_eq!(v2.with(|c| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))).unwrap(), 2);
        v2.with(|c| c.execute("UPDATE projects SET note = 'x'", [])).unwrap();
        let backup = &pre_migration(dir.path())[0];
        assert_eq!(verify(backup).unwrap().projects, 1, "the backup is the database before migrating");
    }

    #[test]
    fn a_schema_1_database_upgrades_to_rollouts_keeping_its_data() {
        let dir = tempfile::tempdir().unwrap();
        let old = Db::open_with(dir.path(), &MIGRATIONS[..1]).unwrap();
        add_project(&old, "kept");
        drop(old);
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(projects(&db), ["kept"]);
        assert_eq!(db.with(|c| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))).unwrap(), SCHEMA_VERSION);
        assert_eq!(db.with(|c| c.query_row("SELECT count(*) FROM rollouts", [], |r| r.get::<_, i64>(0))).unwrap(), 0);
        assert_eq!(verify(&pre_migration(dir.path())[0]).unwrap().schema_version, 1);
    }

    #[test]
    fn a_failed_migration_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let v1 = Db::open_with(dir.path(), &MIGRATIONS[..1]).unwrap();
        add_project(&v1, "kept");
        drop(v1);
        let broken = [MIGRATIONS[0], "ALTER TABLE projects ADD COLUMN note TEXT; SELECT * FROM no_such_table;"];
        let err = Db::open_with(dir.path(), &broken).err().unwrap();
        assert!(err.0.contains("migration 2 failed"), "{err}");
        // Still schema 1, without the half-applied column, with its data, and openable.
        let db = Db::open_with(dir.path(), &MIGRATIONS[..1]).unwrap();
        assert_eq!(projects(&db), ["kept"]);
        assert!(db.with(|c| c.execute("UPDATE projects SET note = 'x'", [])).is_err());
        assert_eq!(pre_migration(dir.path()).len(), 1);
        drop(db);

        // Retrying is not blocked by the first attempt's backup, and each attempt keeps its own.
        let err = Db::open_with(dir.path(), &broken).err().unwrap();
        assert!(err.0.contains("migration 2 failed"), "{err}");
        assert_eq!(pre_migration(dir.path()).len(), 2);
        let fixed = [MIGRATIONS[0], "ALTER TABLE projects ADD COLUMN note TEXT;"];
        assert_eq!(projects(&Db::open_with(dir.path(), &fixed).unwrap()), ["kept"]);
    }

    // Windows refuses to rename a file another process holds open without delete sharing (an
    // antivirus scan, a backup tool): restore must then leave the directory as it found it.
    #[cfg(windows)]
    #[test]
    fn a_restore_that_cannot_move_the_database_aside_changes_nothing() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let db = Db::open(&data).unwrap();
        add_project(&db, "kept");
        let backup = dir.path().join("backup.db");
        db.backup_to(&backup).unwrap();
        drop(db);
        std::fs::write(data.join("tallyset.db-wal"), b"").unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(data.join("tallyset.db-wal")).unwrap();
        let err = restore(&data, &backup).unwrap_err();
        assert!(err.0.contains("nothing was changed"), "{err}");
        drop(held);
        let names: Vec<String> =
            std::fs::read_dir(&data).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.contains(&"tallyset.db".to_string()), "{names:?}");
        assert!(!names.iter().any(|n| n.contains("before-restore")), "{names:?}");
    }

    fn pre_migration(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("tallyset.db.pre-migration-1-"))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn restore_replaces_the_database_after_verifying_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let db = Db::open(&data).unwrap();
        add_project(&db, "before");
        let backup = dir.path().join("backup.db");
        assert_eq!(db.backup_to(&backup).unwrap().projects, 1);
        add_project(&db, "after");
        drop(db);

        // Refused while the directory is in use.
        let held = lock(&data).unwrap();
        assert!(restore(&data, &backup).unwrap_err().0.contains("in use"));
        drop(held);

        // Refused, and nothing changed, for a file that is not a sound backup.
        let garbage = dir.path().join("garbage.db");
        std::fs::write(&garbage, vec![7u8; 8192]).unwrap();
        assert!(restore(&data, &garbage).is_err());
        assert_eq!(projects(&Db::open(&data).unwrap()), ["after", "before"]);

        let (summary, aside) = restore(&data, &backup).unwrap();
        assert_eq!(summary.projects, 1);
        assert_eq!(projects(&Db::open(&data).unwrap()), ["before"]);
        let aside = aside.unwrap();
        assert_eq!(verify(&aside).unwrap().projects, 2, "the replaced database is kept");
    }

    #[test]
    fn a_backup_without_its_history_triggers_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("data")).unwrap();
        for (name, tamper) in [
            ("dropped", "DROP TRIGGER versions_immutable_u"),
            (
                "neutered",
                "DROP TRIGGER audit_events_immutable_d; CREATE TRIGGER audit_events_immutable_d BEFORE DELETE ON audit_events BEGIN SELECT 1; END",
            ),
        ] {
            let file = dir.path().join(format!("{name}.db"));
            db.backup_to(&file).unwrap();
            Connection::open(&file).unwrap().execute_batch(tamper).unwrap();
            let err = verify(&file).unwrap_err().0;
            assert!(err.contains("missing or altered"), "{name}: {err}");
            assert!(restore(&dir.path().join("data"), &file).is_err());
        }
    }
}
