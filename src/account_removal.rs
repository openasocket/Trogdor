//! Reversible local removal. Credentials, running leases and conversation history stay intact.
use crate::{model::validate_id, store::Store};
use anyhow::{Result, ensure};
use rusqlite::{TransactionBehavior, params};
use std::collections::BTreeSet;

fn identity(key: &str) -> Result<Option<(&str, &str)>> {
    if key == "openrouter" {
        return Ok(None);
    }
    let parts: Vec<_> = key.split(':').collect();
    ensure!(
        parts.len() == 3 && matches!(parts[0], "private" | "crew"),
        "Invalid account identity."
    );
    ensure!(
        [
            "codex",
            "claude",
            "antigravity",
            "grok",
            "gemini",
            "opencode",
            "pi",
            "copilot"
        ]
        .contains(&parts[1]),
        "Unknown provider."
    );
    ensure!(
        !parts[2].is_empty()
            && parts[2].len() <= 65
            && parts[2]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "Invalid account identity."
    );
    if parts[0] == "private" {
        validate_id(parts[2])?;
        Ok(Some((parts[1], parts[2])))
    } else {
        Ok(None)
    }
}
impl Store {
    pub fn removed_accounts(&self) -> Result<BTreeSet<String>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT key FROM removed_accounts ORDER BY key LIMIT 501")?;
        let keys = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<BTreeSet<String>>>()?;
        ensure!(keys.len() <= 500, "Removed account list is too large.");
        for key in &keys {
            identity(key)?;
        }
        Ok(keys)
    }
    pub fn remove_account(&self, key: &str) -> Result<()> {
        self.require_live()?;
        let private = identity(key)?;
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM removed_accounts WHERE key=?1)",
            [key],
            |r| r.get(0),
        )?;
        if removed {
            return Ok(());
        }
        let count: usize =
            tx.query_row("SELECT COUNT(*) FROM removed_accounts", [], |r| r.get(0))?;
        ensure!(count < 500, "Restore an account before removing more.");
        if let Some((provider, id)) = private {
            ensure!(
                tx.execute(
                    "UPDATE accounts SET enabled=0 WHERE id=?1 AND provider=?2",
                    params![id, provider]
                )? == 1,
                "Account no longer exists."
            );
            tx.execute("DELETE FROM active WHERE account_id=?1", [id])?;
        }
        tx.execute("INSERT OR IGNORE INTO removed_accounts VALUES(?1)", [key])?;
        tx.commit()?;
        Ok(())
    }
    /// Restoring a managed profile leaves it disabled until the user explicitly enables it.
    pub fn restore_account(&self, key: &str) -> Result<()> {
        self.require_live()?;
        let private = identity(key)?;
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM removed_accounts WHERE key=?1)",
            [key],
            |r| r.get(0),
        )?;
        if !removed {
            return Ok(());
        }
        if let Some((provider, id)) = private {
            let updated = tx.execute(
                "UPDATE accounts SET enabled = 0 WHERE id = ?1 AND provider = ?2",
                params![id, provider],
            )?;
            ensure!(updated == 1, "Account no longer exists.");
            let active_count: usize = tx.query_row(
                "SELECT COUNT(*) FROM accounts
                 WHERE enabled = 1
                    OR NOT EXISTS (
                        SELECT 1 FROM removed_accounts
                        WHERE key = 'private:' || accounts.provider || ':' || accounts.id
                    )",
                [],
                |r| r.get(0),
            )?;
            ensure!(
                active_count < 20,
                "Disable/removal history is retained; remove another account before restoring this one (20 active profiles maximum)."
            );
        }
        tx.execute("DELETE FROM removed_accounts WHERE key=?1", [key])?;
        tx.commit()?;
        Ok(())
    }
}
