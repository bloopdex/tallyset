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
const MIGRATIONS: &[&str] = &[include_str!("migrations/0001_initial.sql")];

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
        db.migrate(existed)?;
        Ok(db)
    }

    fn migrate(&self, existed: bool) -> Result<(), DbError> {
        let mut conn = self.conn.lock().expect("db mutex");
        let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if current > SCHEMA_VERSION {
            return Err(DbError(format!(
                "the database is at schema {current}, newer than this binary supports ({SCHEMA_VERSION}); \
                 run a newer Tallyset or restore a backup"
            )));
        }
        if current == SCHEMA_VERSION {
            return Ok(());
        }
        if existed && current > 0 {
            let backup = self.path.with_extension(format!("db.pre-migration-{current}"));
            conn.execute("VACUUM INTO ?1", [backup.to_string_lossy()])?;
            tracing::info!(backup = %backup.display(), from = current, to = SCHEMA_VERSION, "database backed up before migration");
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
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

    /// A consistent copy of the database (SQLite `VACUUM INTO`).
    pub fn backup_to(&self, dest: &Path) -> Result<(), DbError> {
        if dest.exists() {
            return Err(DbError(format!("{} already exists; refusing to overwrite it", dest.display())));
        }
        self.with(|c| c.execute("VACUUM INTO ?1", [dest.to_string_lossy()]))?;
        Ok(())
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
        assert!(db.backup_to(&dest).is_err());
        Db::open(&dir.path().join("restored")).unwrap();
    }
}
