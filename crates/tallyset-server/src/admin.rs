//! Offline administration, used by `tallyset admin …` against a data directory.

use crate::Db;
use crate::api::{audit, check_slug};
use crate::auth;
use crate::db::now;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

/// Create an administrator (or reset an existing user's password and make them administrator).
pub fn bootstrap(db: &Db, username: &str, password: &str) -> Result<bool, String> {
    check_slug(username).map_err(|e| e.message)?;
    auth::check_password(password).map_err(|e| e.message)?;
    let hash = auth::hash_password(password);
    db.with(|c| -> rusqlite::Result<bool> {
        let tx = c.transaction()?;
        let existing: Option<i64> = tx.query_row("SELECT id FROM users WHERE username = ?1", [username], |r| r.get(0)).optional()?;
        let created = match existing {
            Some(id) => {
                tx.execute("UPDATE users SET password_hash = ?1, is_admin = 1, disabled = 0 WHERE id = ?2", params![hash, id])?;
                tx.execute("DELETE FROM sessions WHERE user_id = ?1", [id])?;
                tx.execute("UPDATE tokens SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL", params![now(), id])?;
                false
            }
            None => {
                tx.execute(
                    "INSERT INTO users (username, password_hash, is_admin, created_at) VALUES (?1, ?2, 1, ?3)",
                    params![username, hash, now()],
                )?;
                true
            }
        };
        audit(
            &tx,
            "local-admin",
            if created { "user.bootstrapped" } else { "user.recovered" },
            None,
            &format!("user:{username}"),
            json!({}),
        )?;
        tx.commit()?;
        Ok(created)
    })
    .map_err(|e| e.to_string())
}

/// Issue an API token for `username`; the token is returned once and stored only as a hash.
pub fn issue_token(db: &Db, username: &str, name: &str) -> Result<String, String> {
    let (token, hash, prefix) = auth::new_token("api");
    db.with(|c| -> Result<(), String> {
        let tx = c.transaction().map_err(|e| e.to_string())?;
        let id: i64 = tx
            .query_row("SELECT id FROM users WHERE username = ?1 AND disabled = 0", [username], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no active user `{username}`"))?;
        tx.execute(
            "INSERT INTO tokens (kind, name, hash, prefix, user_id, created_by, created_at) VALUES ('api', ?1, ?2, ?3, ?4, 'local-admin', ?5)",
            params![name, hash, prefix, id, now()],
        )
        .map_err(|e| e.to_string())?;
        audit(&tx, "local-admin", "token.created", None, &format!("user:{username}"), json!({"name": name})).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(token)
}
