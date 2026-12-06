//! The triage store: one SQLite file on this machine (`<state>/omamail/triage.sqlite3`, private to
//! the user) that the app, the CLI and agents share. It holds what Outlook cannot: the header copy of
//! past mail that learning reads, decisions, sender rules, the client and team lists, and the
//! commitment ledger. Outlook keeps the mailbox state (categories and flags); nothing here is the
//! only copy of anything in the mailbox.
//!
//! The schema is versioned with `PRAGMA user_version`: `SCHEMA[n]` takes version `n` to `n + 1`,
//! inside one transaction, and a file from a newer build is refused rather than read.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

pub(crate) const FAILED: &str = "triage_store_failed";

const SCHEMA: &[&str] = &[
    r#"
CREATE TABLE messages (
    account       TEXT NOT NULL,
    id            TEXT NOT NULL,
    thread_id     TEXT NOT NULL,
    folder        TEXT NOT NULL,
    date          TEXT,
    from_email    TEXT NOT NULL DEFAULT '',
    from_name     TEXT NOT NULL DEFAULT '',
    to_emails     TEXT NOT NULL DEFAULT '[]',
    cc_emails     TEXT NOT NULL DEFAULT '[]',
    subject       TEXT NOT NULL DEFAULT '',
    snippet       TEXT NOT NULL DEFAULT '',
    message_id    TEXT NOT NULL DEFAULT '',
    in_reply_to   TEXT NOT NULL DEFAULT '',
    unread        INTEGER NOT NULL DEFAULT 0,
    flag_status   TEXT NOT NULL DEFAULT 'notFlagged',
    flag_due      TEXT,
    categories    TEXT NOT NULL DEFAULT '[]',
    seen_at       TEXT NOT NULL,
    PRIMARY KEY (account, id)
);
CREATE INDEX messages_thread ON messages (account, thread_id);
CREATE INDEX messages_from ON messages (from_email);
CREATE INDEX messages_date ON messages (account, folder, date);

CREATE TABLE history (
    account     TEXT NOT NULL,
    folder      TEXT NOT NULL,
    since       TEXT NOT NULL,
    next_token  TEXT NOT NULL DEFAULT '',
    oldest      TEXT,
    imported    INTEGER NOT NULL DEFAULT 0,
    done        INTEGER NOT NULL DEFAULT 0,
    updated_at  TEXT NOT NULL,
    PRIMARY KEY (account, folder)
);

CREATE TABLE decisions (
    id          INTEGER PRIMARY KEY,
    account     TEXT NOT NULL,
    thread_id   TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    decision    TEXT NOT NULL,
    detail      TEXT NOT NULL DEFAULT '{}',
    source      TEXT NOT NULL CHECK (source IN ('you', 'implicit', 'rule', 'agent', 'auto')),
    suggested   TEXT,
    confidence  REAL,
    decided_at  TEXT NOT NULL,
    undone_at   TEXT
);
CREATE INDEX decisions_thread ON decisions (account, thread_id);

CREATE TABLE sender_rules (
    pattern     TEXT PRIMARY KEY,
    rule        TEXT NOT NULL CHECK (rule IN ('noise', 'act', 'digest', 'never_automate', 'screened_in', 'screened_out')),
    created_at  TEXT NOT NULL
);

CREATE TABLE clients (
    domain      TEXT PRIMARY KEY,
    name        TEXT NOT NULL DEFAULT '',
    source      TEXT NOT NULL CHECK (source IN ('manual', 'learned')),
    added_at    TEXT NOT NULL
);

CREATE TABLE team (
    email       TEXT PRIMARY KEY,
    name        TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL CHECK (kind IN ('teammate', 'agent')),
    added_at    TEXT NOT NULL
);

CREATE TABLE commitments (
    id          INTEGER PRIMARY KEY,
    account     TEXT NOT NULL,
    thread_id   TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    direction   TEXT NOT NULL CHECK (direction IN ('owe', 'waiting', 'delegated')),
    who         TEXT NOT NULL,
    what        TEXT NOT NULL,
    due_at      TEXT,
    status      TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'done', 'dropped')),
    created_at  TEXT NOT NULL,
    closed_at   TEXT
);
CREATE INDEX commitments_open ON commitments (status, due_at);
"#,
    r#"
-- Version 2: sender rules may file mail as any filed kind, not only Noise or Digest.
CREATE TABLE sender_rules_v2 (
    pattern     TEXT PRIMARY KEY,
    rule        TEXT NOT NULL CHECK (rule IN ('noise', 'digest', 'finance', 'order', 'act', 'never_automate', 'screened_in', 'screened_out')),
    created_at  TEXT NOT NULL
);
INSERT INTO sender_rules_v2 (pattern, rule, created_at) SELECT pattern, rule, created_at FROM sender_rules;
DROP TABLE sender_rules;
ALTER TABLE sender_rules_v2 RENAME TO sender_rules;
"#,
];

/// One message's header copy, as the history import writes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Message {
    pub id: String,
    pub thread_id: String,
    pub date: Option<String>,
    pub from_email: String,
    pub from_name: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    pub snippet: String,
    pub message_id: String,
    pub in_reply_to: String,
    pub unread: bool,
    pub flag_status: String,
    pub flag_due: Option<String>,
    pub categories: Vec<String>,
}

/// Where the history import of one folder stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Progress {
    pub since: String,
    pub next_token: String,
    pub oldest: Option<String>,
    pub imported: i64,
    pub done: bool,
}

pub(crate) struct Store {
    conn: Connection,
}

fn failed<E>(_: E) -> &'static str {
    FAILED
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

impl Store {
    /// The store of this user, made on first use.
    pub(crate) fn open() -> Result<Store, &'static str> {
        let state = crate::platform::dirs::AppDirs::discover()?.state;
        crate::cache::directories(&state, &["omamail"], true)?.ok_or(FAILED)?;
        Store::open_at(&state.join("omamail").join("triage.sqlite3"))
    }

    pub(crate) fn open_at(path: &Path) -> Result<Store, &'static str> {
        let conn = Connection::open(path).map_err(failed)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .map_err(failed)?;
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(failed)?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(failed)?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(failed)?;
        let mut store = Store { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<(), &'static str> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(failed)?;
        let version = usize::try_from(version).map_err(failed)?;
        if version > SCHEMA.len() {
            return Err("triage_store_newer");
        }
        for (step, sql) in SCHEMA.iter().enumerate().skip(version) {
            let tx = self.conn.transaction().map_err(failed)?;
            tx.execute_batch(sql).map_err(failed)?;
            tx.pragma_update(None, "user_version", (step + 1) as i64)
                .map_err(failed)?;
            tx.commit().map_err(failed)?;
        }
        Ok(())
    }

    pub(crate) fn version(&self) -> Result<usize, &'static str> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(failed)?;
        usize::try_from(version).map_err(failed)
    }

    /// Writes the header copies of one folder's messages, replacing what an earlier import had for
    /// the same ids (a message moved since is in its new folder).
    pub(crate) fn put_messages(
        &mut self,
        account: &str,
        folder: &str,
        messages: &[Message],
    ) -> Result<usize, &'static str> {
        let tx = self.conn.transaction().map_err(failed)?;
        let seen = now();
        {
            let mut put = tx
                .prepare_cached(
                    "INSERT INTO messages (account, id, thread_id, folder, date, from_email, from_name,
                         to_emails, cc_emails, subject, snippet, message_id, in_reply_to, unread,
                         flag_status, flag_due, categories, seen_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
                     ON CONFLICT (account, id) DO UPDATE SET
                         thread_id = excluded.thread_id, folder = excluded.folder, date = excluded.date,
                         from_email = excluded.from_email, from_name = excluded.from_name,
                         to_emails = excluded.to_emails, cc_emails = excluded.cc_emails,
                         subject = excluded.subject, snippet = excluded.snippet,
                         message_id = excluded.message_id, in_reply_to = excluded.in_reply_to,
                         unread = excluded.unread, flag_status = excluded.flag_status,
                         flag_due = excluded.flag_due, categories = excluded.categories,
                         seen_at = excluded.seen_at",
                )
                .map_err(failed)?;
            for m in messages {
                put.execute(params![
                    account,
                    m.id,
                    m.thread_id,
                    folder,
                    m.date,
                    m.from_email,
                    m.from_name,
                    serde_json::to_string(&m.to).map_err(failed)?,
                    serde_json::to_string(&m.cc).map_err(failed)?,
                    m.subject,
                    m.snippet,
                    m.message_id,
                    m.in_reply_to,
                    m.unread,
                    m.flag_status,
                    m.flag_due,
                    serde_json::to_string(&m.categories).map_err(failed)?,
                    seen,
                ])
                .map_err(failed)?;
            }
        }
        tx.commit().map_err(failed)?;
        Ok(messages.len())
    }

    pub(crate) fn progress(
        &self,
        account: &str,
        folder: &str,
    ) -> Result<Option<Progress>, &'static str> {
        self.conn
            .query_row(
                "SELECT since, next_token, oldest, imported, done FROM history
                 WHERE account = ?1 AND folder = ?2",
                params![account, folder],
                |row| {
                    Ok(Progress {
                        since: row.get(0)?,
                        next_token: row.get(1)?,
                        oldest: row.get(2)?,
                        imported: row.get(3)?,
                        done: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    pub(crate) fn set_progress(
        &self,
        account: &str,
        folder: &str,
        progress: &Progress,
    ) -> Result<(), &'static str> {
        self.conn
            .execute(
                "INSERT INTO history (account, folder, since, next_token, oldest, imported, done, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (account, folder) DO UPDATE SET
                     since = excluded.since, next_token = excluded.next_token,
                     oldest = excluded.oldest, imported = excluded.imported,
                     done = excluded.done, updated_at = excluded.updated_at",
                params![
                    account,
                    folder,
                    progress.since,
                    progress.next_token,
                    progress.oldest,
                    progress.imported,
                    progress.done,
                    now(),
                ],
            )
            .map(|_| ())
            .map_err(failed)
    }

    /// Every folder's import, with the messages the store holds for it.
    pub(crate) fn history(&self) -> Result<Vec<(String, String, Progress, i64)>, &'static str> {
        let mut query = self
            .conn
            .prepare(
                "SELECT h.account, h.folder, h.since, h.next_token, h.oldest, h.imported, h.done,
                        (SELECT count(*) FROM messages m WHERE m.account = h.account AND m.folder = h.folder)
                 FROM history h ORDER BY h.account, h.folder",
            )
            .map_err(failed)?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    Progress {
                        since: row.get(2)?,
                        next_token: row.get(3)?,
                        oldest: row.get(4)?,
                        imported: row.get(5)?,
                        done: row.get(6)?,
                    },
                    row.get(7)?,
                ))
            })
            .map_err(failed)?;
        rows.collect::<Result<_, _>>().map_err(failed)
    }
}

/// A decision as the store keeps it: one row per message it applied to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Decision {
    pub id: i64,
    pub account: String,
    pub thread_id: String,
    pub message_id: String,
    pub decision: String,
    pub detail: serde_json::Value,
    pub undone: bool,
}

/// One received message as learning reads it: its headers, what you did with it, and the
/// decision you (or a rule) took on it in Triage, if any.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Example {
    pub account: String,
    pub id: String,
    pub thread_id: String,
    pub folder: String,
    pub date: String,
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    pub unread: bool,
    pub flagged: bool,
    pub categories: Vec<String>,
    /// You sent a message in the conversation after it.
    pub replied: bool,
    /// The latest decision on it that was not undone, and who took it (`you` or `rule`).
    pub decided: Option<(String, String)>,
}

impl Store {
    /// Every received message the store holds, for learning.
    pub(crate) fn examples(&self) -> Result<Vec<Example>, &'static str> {
        use std::collections::HashMap;
        // When you last wrote in each conversation, and the latest live decision on each message:
        // read once, so each message costs nothing more.
        let mut sent: HashMap<(String, String), String> = HashMap::new();
        let rows = self
            .conn
            .prepare(
                "SELECT account, thread_id, max(date) FROM messages
                 WHERE folder = 'sent' AND date IS NOT NULL GROUP BY account, thread_id",
            )
            .map_err(failed)?
            .query_map([], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        sent.extend(rows);
        let mut decided: HashMap<(String, String), (String, String)> = HashMap::new();
        let rows = self
            .conn
            .prepare(
                "SELECT account, message_id, decision, source FROM decisions
                 WHERE undone_at IS NULL ORDER BY id",
            )
            .map_err(failed)?
            .query_map([], |row| {
                Ok(((row.get(0)?, row.get(1)?), (row.get(2)?, row.get(3)?)))
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        decided.extend(rows);
        let mut examples: Vec<Example> = self
            .conn
            .prepare(
                "SELECT account, id, thread_id, folder, coalesce(date, ''), lower(from_email),
                        to_emails, cc_emails, subject, unread, flag_status != 'notFlagged', categories
                 FROM messages WHERE folder != 'sent'",
            )
            .map_err(failed)?
            .query_map([], |row| {
                let list = |at: usize| -> rusqlite::Result<Vec<String>> {
                    let text: String = row.get(at)?;
                    Ok(serde_json::from_str(&text).unwrap_or_default())
                };
                Ok(Example {
                    account: row.get(0)?,
                    id: row.get(1)?,
                    thread_id: row.get(2)?,
                    folder: row.get(3)?,
                    date: row.get(4)?,
                    from: row.get(5)?,
                    to: list(6)?,
                    cc: list(7)?,
                    subject: row.get(8)?,
                    unread: row.get(9)?,
                    flagged: row.get(10)?,
                    categories: list(11)?,
                    replied: false,
                    decided: None,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        for e in &mut examples {
            let key = (e.account.clone(), e.thread_id.clone());
            e.replied = !e.date.is_empty() && sent.get(&key).is_some_and(|last| *last > e.date);
            e.decided = decided.remove(&(e.account.clone(), e.id.clone()));
        }
        Ok(examples)
    }

    /// How much learning has to read: messages and decisions, to tell when it changed.
    pub(crate) fn learning_size(&self) -> Result<(i64, i64), &'static str> {
        self.conn
            .query_row(
                "SELECT (SELECT count(*) FROM messages),
                        (SELECT coalesce(max(id), 0) + count(undone_at) FROM decisions)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(failed)
    }

    /// The header copy of one message, as last seen.
    pub(crate) fn message(&self, account: &str, id: &str) -> Result<Option<Message>, &'static str> {
        self.conn
            .query_row(
                "SELECT id, thread_id, date, from_email, from_name, to_emails, cc_emails, subject,
                        snippet, message_id, in_reply_to, unread, flag_status, flag_due, categories
                 FROM messages WHERE account = ?1 AND id = ?2",
                params![account, id],
                |row| {
                    let list = |at: usize| -> rusqlite::Result<Vec<String>> {
                        let text: String = row.get(at)?;
                        Ok(serde_json::from_str(&text).unwrap_or_default())
                    };
                    Ok(Message {
                        id: row.get(0)?,
                        thread_id: row.get(1)?,
                        date: row.get(2)?,
                        from_email: row.get(3)?,
                        from_name: row.get(4)?,
                        to: list(5)?,
                        cc: list(6)?,
                        subject: row.get(7)?,
                        snippet: row.get(8)?,
                        message_id: row.get(9)?,
                        in_reply_to: row.get(10)?,
                        unread: row.get(11)?,
                        flag_status: row.get(12)?,
                        flag_due: row.get(13)?,
                        categories: list(14)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    /// Every message the store holds of one conversation, oldest first, with the folder it was
    /// last seen in.
    pub(crate) fn thread(
        &self,
        account: &str,
        thread_id: &str,
    ) -> Result<Vec<(String, Message)>, &'static str> {
        let ids: Vec<(String, String)> = self
            .conn
            .prepare_cached(
                "SELECT id, folder FROM messages WHERE account = ?1 AND thread_id = ?2
                 ORDER BY date, id LIMIT 200",
            )
            .map_err(failed)?
            .query_map(params![account, thread_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        let mut found = Vec::with_capacity(ids.len());
        for (id, folder) in ids {
            if let Some(message) = self.message(account, &id)? {
                found.push((folder, message));
            }
        }
        Ok(found)
    }

    /// Records one decision on the messages it applied to, each with its own detail (what the
    /// message was before, for undo), and answers the new rows' ids in the same order.
    pub(crate) fn record(
        &mut self,
        account: &str,
        thread_id: &str,
        decision: &str,
        source: &str,
        rows: &[(String, serde_json::Value)],
    ) -> Result<Vec<i64>, &'static str> {
        let tx = self.conn.transaction().map_err(failed)?;
        let at = now();
        let mut ids = Vec::with_capacity(rows.len());
        {
            let mut put = tx
                .prepare_cached(
                    "INSERT INTO decisions (account, thread_id, message_id, decision, detail, source, decided_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(failed)?;
            for (message, detail) in rows {
                put.execute(params![
                    account,
                    thread_id,
                    message,
                    decision,
                    detail.to_string(),
                    source,
                    at
                ])
                .map_err(failed)?;
                ids.push(tx.last_insert_rowid());
            }
        }
        tx.commit().map_err(failed)?;
        Ok(ids)
    }

    /// Every sender rule, by pattern: `(pattern, rule)`.
    pub(crate) fn rules(&self) -> Result<Vec<(String, String)>, &'static str> {
        self.conn
            .prepare_cached("SELECT pattern, rule FROM sender_rules ORDER BY pattern")
            .map_err(failed)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Sets a sender's rule, or removes it with `None`; answers the rule it had before.
    pub(crate) fn set_rule(
        &self,
        pattern: &str,
        rule: Option<&str>,
    ) -> Result<Option<String>, &'static str> {
        let prior: Option<String> = self
            .conn
            .query_row(
                "SELECT rule FROM sender_rules WHERE pattern = ?1",
                params![pattern],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        match rule {
            Some(rule) => self.conn.execute(
                "INSERT INTO sender_rules (pattern, rule, created_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (pattern) DO UPDATE SET rule = excluded.rule, created_at = excluded.created_at",
                params![pattern, rule, now()],
            ),
            None => self
                .conn
                .execute("DELETE FROM sender_rules WHERE pattern = ?1", params![pattern]),
        }
        .map_err(failed)?;
        Ok(prior)
    }

    /// Everyone you have corresponded with, in any mailbox, in lower case: who sent mail now out
    /// of the Inbox (archived, deleted, or your own sent mail), and who you wrote to.
    pub(crate) fn known_senders(&self) -> Result<std::collections::HashSet<String>, &'static str> {
        let mut known = std::collections::HashSet::new();
        let rows = self
            .conn
            .prepare_cached(
                "SELECT DISTINCT lower(from_email) FROM messages WHERE folder != 'inbox' AND from_email != ''
                 UNION
                 SELECT DISTINCT lower(j.value) FROM messages, json_each(messages.to_emails) AS j
                 WHERE folder = 'sent'
                 UNION
                 SELECT DISTINCT lower(j.value) FROM messages, json_each(messages.cc_emails) AS j
                 WHERE folder = 'sent'",
            )
            .map_err(failed)?
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        known.extend(rows);
        Ok(known)
    }

    /// Whether a mailbox's past mail has been read, so a sender not in it is new.
    pub(crate) fn history_done(&self, account: &str) -> Result<bool, &'static str> {
        Ok(["sent", "archive"].iter().all(|folder| {
            self.progress(account, folder)
                .ok()
                .flatten()
                .is_some_and(|p| p.done)
        }))
    }

    /// The client list: `(domain or address, name)`, a domain meaning everyone there.
    pub(crate) fn clients(&self) -> Result<Vec<(String, String)>, &'static str> {
        self.conn
            .prepare_cached("SELECT domain, name FROM clients ORDER BY domain")
            .map_err(failed)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Adds a domain or address to the client list by hand, or removes it; answers whether it
    /// was on the list before.
    pub(crate) fn set_client(&self, key: &str, client: bool) -> Result<bool, &'static str> {
        let was = self
            .conn
            .query_row(
                "SELECT 1 FROM clients WHERE domain = ?1",
                params![key],
                |_| Ok(()),
            )
            .optional()
            .map_err(failed)?
            .is_some();
        if client {
            self.conn.execute(
                "INSERT INTO clients (domain, source, added_at) VALUES (?1, 'manual', ?2)
                 ON CONFLICT (domain) DO NOTHING",
                params![key, now()],
            )
        } else {
            self.conn
                .execute("DELETE FROM clients WHERE domain = ?1", params![key])
        }
        .map_err(failed)?;
        Ok(was)
    }

    /// Keeps what was suggested beside decisions just recorded.
    pub(crate) fn suggested(
        &self,
        ids: &[i64],
        suggested: Option<&str>,
        confidence: Option<f64>,
    ) -> Result<(), &'static str> {
        if suggested.is_none() {
            return Ok(());
        }
        let mut put = self
            .conn
            .prepare_cached("UPDATE decisions SET suggested = ?2, confidence = ?3 WHERE id = ?1")
            .map_err(failed)?;
        for id in ids {
            put.execute(params![id, suggested, confidence])
                .map_err(failed)?;
        }
        Ok(())
    }

    /// The decisions with these ids that exist, in id order.
    pub(crate) fn decisions(&self, ids: &[i64]) -> Result<Vec<Decision>, &'static str> {
        let mut query = self
            .conn
            .prepare_cached(
                "SELECT id, account, thread_id, message_id, decision, detail, undone_at IS NOT NULL
                 FROM decisions WHERE id = ?1",
            )
            .map_err(failed)?;
        let mut found = Vec::new();
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        for id in sorted {
            let row = query
                .query_row(params![id], |row| {
                    let detail: String = row.get(5)?;
                    Ok(Decision {
                        id: row.get(0)?,
                        account: row.get(1)?,
                        thread_id: row.get(2)?,
                        message_id: row.get(3)?,
                        decision: row.get(4)?,
                        detail: serde_json::from_str(&detail).unwrap_or_default(),
                        undone: row.get(6)?,
                    })
                })
                .optional()
                .map_err(failed)?;
            found.extend(row);
        }
        Ok(found)
    }

    /// Marks decisions undone: they stay as a record, and learning reads them as taken back.
    pub(crate) fn set_undone(&self, ids: &[i64]) -> Result<(), &'static str> {
        let at = now();
        for id in ids {
            self.conn
                .execute(
                    "UPDATE decisions SET undone_at = ?2 WHERE id = ?1 AND undone_at IS NULL",
                    params![id, at],
                )
                .map_err(failed)?;
        }
        Ok(())
    }
}

/// A store file of its own for one test.
#[cfg(test)]
pub(crate) fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "omamail-triage-{name}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("triage.sqlite3")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, subject: &str) -> Message {
        Message {
            id: id.into(),
            thread_id: "t1".into(),
            date: Some("2026-11-01T10:00:00.000Z".into()),
            from_email: "bob@client.example".into(),
            subject: subject.into(),
            flag_status: "notFlagged".into(),
            to: vec!["me@example.org".into()],
            ..Message::default()
        }
    }

    #[test]
    fn a_new_store_is_made_private_at_the_latest_version_and_opens_again_unchanged() {
        let path = scratch("open");
        let store = Store::open_at(&path).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA.len());
        drop(store);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(
            Store::open_at(&path).unwrap().version().unwrap(),
            SCHEMA.len()
        );
        // A file from a newer build is refused, not read.
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", SCHEMA.len() as i64 + 1)
            .unwrap();
        drop(conn);
        assert_eq!(Store::open_at(&path).err(), Some("triage_store_newer"));
    }

    #[test]
    fn a_version_one_store_keeps_its_rules_and_takes_the_new_kinds() {
        let path = scratch("v1");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute(
                "INSERT INTO sender_rules (pattern, rule, created_at) VALUES ('a@x.org', 'digest', 'then')",
                [],
            )
            .unwrap();
        }
        let store = Store::open_at(&path).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA.len());
        assert_eq!(
            store.rules().unwrap(),
            [("a@x.org".to_owned(), "digest".to_owned())]
        );
        assert_eq!(
            store.set_rule("@bank.example", Some("finance")).unwrap(),
            None
        );
        assert_eq!(
            store.set_rule("a@x.org", Some("noise")).unwrap(),
            Some("digest".into())
        );
        assert_eq!(
            store.set_rule("a@x.org", None).unwrap(),
            Some("noise".into())
        );
        assert_eq!(
            store.rules().unwrap(),
            [("@bank.example".to_owned(), "finance".to_owned())]
        );
        assert!(store.set_rule("b@x.org", Some("sometimes")).is_err());
        assert!(!store.set_client("acme.example", true).unwrap());
        assert!(store.set_client("acme.example", true).unwrap());
        assert_eq!(
            store.clients().unwrap(),
            [("acme.example".to_owned(), String::new())]
        );
        assert!(store.set_client("acme.example", false).unwrap());
        assert!(store.clients().unwrap().is_empty());
    }

    #[test]
    fn known_senders_are_who_wrote_mail_now_filed_and_who_you_wrote_to() {
        let mut store = Store::open_at(&scratch("known")).unwrap();
        let account = "m365:me@example.org";
        let from = |id: &str, who: &str| Message {
            from_email: who.into(),
            ..message(id, "s")
        };
        store
            .put_messages(account, "inbox", &[from("1", "new@x.org")])
            .unwrap();
        store
            .put_messages(account, "archive", &[from("2", "Old@X.org")])
            .unwrap();
        let mut sent = from("3", "me@example.org");
        sent.to = vec!["Ann@Y.org".into()];
        sent.cc = vec!["bob@y.org".into()];
        store.put_messages(account, "sent", &[sent]).unwrap();
        let known = store.known_senders().unwrap();
        let mut list: Vec<_> = known.into_iter().collect();
        list.sort();
        assert_eq!(
            list,
            ["ann@y.org", "bob@y.org", "me@example.org", "old@x.org"]
        );
        assert!(!store.history_done(account).unwrap());
    }

    #[test]
    fn a_message_imported_twice_is_one_row_in_the_folder_it_was_last_seen_in() {
        let mut store = Store::open_at(&scratch("put")).unwrap();
        let account = "m365:me@example.org";
        store
            .put_messages(
                account,
                "inbox",
                &[message("a", "Quote"), message("b", "Hi")],
            )
            .unwrap();
        store
            .put_messages(account, "archive", &[message("a", "Quote")])
            .unwrap();
        let rows: Vec<(String, String, String)> = store
            .conn
            .prepare("SELECT id, folder, to_emails FROM messages ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("a".into(), "archive".into(), r#"["me@example.org"]"#.into()),
                ("b".into(), "inbox".into(), r#"["me@example.org"]"#.into()),
            ]
        );
    }

    #[test]
    fn progress_is_kept_per_folder_and_listed_with_its_message_count() {
        let mut store = Store::open_at(&scratch("progress")).unwrap();
        let account = "m365:me@example.org";
        assert_eq!(store.progress(account, "sent").unwrap(), None);
        let first = Progress {
            since: "2025-12-06T00:00:00Z".into(),
            next_token: "token".into(),
            oldest: Some("2026-10-01T00:00:00Z".into()),
            imported: 1,
            done: false,
        };
        store.set_progress(account, "sent", &first).unwrap();
        store
            .put_messages(account, "sent", &[message("s", "Re: Quote")])
            .unwrap();
        let finished = Progress {
            done: true,
            next_token: String::new(),
            ..first.clone()
        };
        store.set_progress(account, "sent", &finished).unwrap();
        assert_eq!(
            store.progress(account, "sent").unwrap(),
            Some(finished.clone())
        );
        assert_eq!(
            store.history().unwrap(),
            vec![(account.into(), "sent".into(), finished, 1)]
        );
    }
}
