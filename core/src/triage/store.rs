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
    r#"
-- Version 3: pre-triage (thresholds per decision, what the runner has told you), the Daily
-- Digest, orders and receipts, and trips.
CREATE TABLE automation (
    decision    TEXT PRIMARY KEY,
    automatic   INTEGER NOT NULL DEFAULT 0,
    auto_at     REAL NOT NULL,
    pile_at     REAL NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE notices (
    account     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('exception', 'watch', 'delivery', 'digest')),
    detail      TEXT NOT NULL DEFAULT '',
    noticed_at  TEXT NOT NULL,
    PRIMARY KEY (account, message_id, kind)
);

CREATE TABLE digests (
    id          INTEGER PRIMARY KEY,
    built_at    TEXT NOT NULL,
    body        TEXT NOT NULL,
    opened_at   TEXT
);

CREATE TABLE digest_items (
    account     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    thread_id   TEXT NOT NULL,
    from_email  TEXT NOT NULL DEFAULT '',
    from_name   TEXT NOT NULL DEFAULT '',
    subject     TEXT NOT NULL DEFAULT '',
    date        TEXT,
    text        TEXT NOT NULL DEFAULT '',
    links       TEXT NOT NULL DEFAULT '[]',
    captured_at TEXT NOT NULL,
    digest_id   INTEGER REFERENCES digests (id),
    PRIMARY KEY (account, message_id)
);
CREATE INDEX digest_items_pending ON digest_items (digest_id, captured_at);

CREATE TABLE digest_votes (
    digest_id   INTEGER NOT NULL REFERENCES digests (id),
    item        INTEGER NOT NULL,
    vote        TEXT NOT NULL CHECK (vote IN ('up', 'down', 'more', 'save')),
    topic       TEXT NOT NULL DEFAULT '',
    sources     TEXT NOT NULL DEFAULT '[]',
    voted_at    TEXT NOT NULL,
    PRIMARY KEY (digest_id, item, vote)
);

CREATE TABLE orders (
    account     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    thread_id   TEXT NOT NULL,
    merchant    TEXT NOT NULL DEFAULT '',
    order_no    TEXT NOT NULL DEFAULT '',
    status      TEXT NOT NULL DEFAULT 'receipt' CHECK (status IN ('ordered', 'shipped', 'out_for_delivery', 'delivered', 'problem', 'cancelled', 'refunded', 'receipt')),
    item        TEXT NOT NULL DEFAULT '',
    carrier     TEXT NOT NULL DEFAULT '',
    tracking    TEXT NOT NULL DEFAULT '',
    amount      TEXT NOT NULL DEFAULT '',
    expected    TEXT,
    date        TEXT,
    subject     TEXT NOT NULL DEFAULT '',
    business    INTEGER,
    captured_at TEXT NOT NULL,
    PRIMARY KEY (account, message_id)
);
CREATE INDEX orders_by_order ON orders (merchant, order_no);

CREATE TABLE trips (
    account     TEXT NOT NULL,
    thread_id   TEXT NOT NULL,
    ends_on     TEXT NOT NULL,
    dated       INTEGER NOT NULL,
    subject     TEXT NOT NULL DEFAULT '',
    archived_at TEXT,
    PRIMARY KEY (account, thread_id)
);
"#,
    r#"
CREATE TABLE verdicts (
    account     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    decision    TEXT NOT NULL,
    probability REAL NOT NULL,
    basis       TEXT NOT NULL,
    read_at     TEXT NOT NULL,
    PRIMARY KEY (account, message_id)
);
"#,
    r#"
-- Version 5: which messages the commitment ledger has read, so none is sent to the AI twice.
CREATE TABLE commitment_reads (
    account     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    found       INTEGER NOT NULL,
    read_at     TEXT NOT NULL,
    PRIMARY KEY (account, message_id)
);
"#,
    r#"
-- Version 6: each conversation's TLDR, read by OpenAI ahead of you, kept by its newest message.
CREATE TABLE briefs (
    account     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    ask         TEXT NOT NULL,
    changed     TEXT NOT NULL DEFAULT '',
    replies     TEXT NOT NULL DEFAULT '[]',
    decision    TEXT NOT NULL DEFAULT '',
    why         TEXT NOT NULL DEFAULT '',
    read_at     TEXT NOT NULL,
    PRIMARY KEY (account, message_id)
);
"#,
];

/// A conversation's TLDR: what the sender wants, what changed, replies to start from, and the
/// decision OpenAI would make.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Brief {
    pub ask: String,
    pub changed: String,
    pub replies: Vec<String>,
    pub decision: String,
    pub why: String,
}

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

/// A promise in the ledger: `owe` (the owner promised it) or `waiting` (someone promised the
/// owner, or the owner asked and waits), with the subject and date of the message it came from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Commitment {
    pub id: i64,
    pub thread_id: String,
    pub message_id: String,
    pub direction: String,
    pub who: String,
    pub what: String,
    pub due_at: Option<String>,
    pub status: String,
    pub created_at: String,
    pub closed_at: Option<String>,
    pub subject: String,
    pub source_date: Option<String>,
}

/// A promise found in a message, before it is in the ledger.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub direction: String,
    pub who: String,
    pub what: String,
    pub due_at: Option<String>,
}

const COMMITMENT_COLUMNS: &str = "c.id, c.thread_id, c.message_id, c.direction, c.who, c.what,
    c.due_at, c.status, c.created_at, c.closed_at, coalesce(m.subject, ''), m.date";

fn commitment_row(row: &rusqlite::Row) -> rusqlite::Result<Commitment> {
    Ok(Commitment {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        message_id: row.get(2)?,
        direction: row.get(3)?,
        who: row.get(4)?,
        what: row.get(5)?,
        due_at: row.get(6)?,
        status: row.get(7)?,
        created_at: row.get(8)?,
        closed_at: row.get(9)?,
        subject: row.get(10)?,
        source_date: row.get(11)?,
    })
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
        store.migrate(path)?;
        Ok(store)
    }

    fn migrate(&mut self, path: &Path) -> Result<(), &'static str> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(failed)?;
        let version = usize::try_from(version).map_err(failed)?;
        if version > SCHEMA.len() {
            return Err("triage_store_newer");
        }
        // A store that holds something is copied, as it was, before it is upgraded.
        if version > 0 && version < SCHEMA.len() {
            let mut backup = path.as_os_str().to_owned();
            backup.push(format!(".v{version}-backup"));
            let backup = std::path::PathBuf::from(backup);
            if !backup.exists() {
                self.conn
                    .execute("VACUUM INTO ?1", params![backup.to_string_lossy()])
                    .map_err(failed)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o600))
                        .map_err(failed)?;
                }
            }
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

    /// OpenAI's saved verdicts on a mailbox's messages, read against `basis` (the model, its
    /// guide and your rules): `(message_id, decision, probability)`.
    pub(crate) fn verdicts(
        &self,
        account: &str,
        basis: &str,
    ) -> Result<Vec<(String, String, f64)>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT message_id, decision, probability FROM verdicts
                 WHERE account = ?1 AND basis = ?2",
            )
            .map_err(failed)?
            .query_map(params![account, basis], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)
    }

    /// Keeps OpenAI's verdicts, so a restart does not pay to read the Inbox again. Verdicts read
    /// against another basis, or more than 60 days ago, are dropped: nothing uses them.
    pub(crate) fn save_verdicts(
        &mut self,
        account: &str,
        basis: &str,
        verdicts: &[(String, String, f64)],
    ) -> Result<(), &'static str> {
        let at = now();
        let stale = (chrono::Utc::now() - chrono::Duration::days(60))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let tx = self.conn.transaction().map_err(failed)?;
        tx.execute(
            "DELETE FROM verdicts WHERE basis <> ?1 OR read_at < ?2",
            params![basis, stale],
        )
        .map_err(failed)?;
        for (message, decision, probability) in verdicts {
            tx.execute(
                "INSERT INTO verdicts (account, message_id, decision, probability, basis, read_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (account, message_id) DO UPDATE SET decision = excluded.decision,
                   probability = excluded.probability, basis = excluded.basis,
                   read_at = excluded.read_at",
                params![account, message, decision, probability, basis, at],
            )
            .map_err(failed)?;
        }
        tx.commit().map_err(failed)
    }

    /// Forgets every saved verdict, so the Inbox is read again; answers how many there were.
    pub(crate) fn forget_verdicts(&self) -> Result<usize, &'static str> {
        self.conn
            .execute("DELETE FROM verdicts", [])
            .map_err(failed)
    }

    /// Everyone you have written to (To or Cc of your sent mail), lowercased.
    pub(crate) fn written_to(&self) -> Result<std::collections::HashSet<String>, &'static str> {
        let rows = self
            .conn
            .prepare_cached(
                "SELECT DISTINCT lower(j.value) FROM messages, json_each(messages.to_emails) AS j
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
        Ok(rows.into_iter().collect())
    }

    /// What you have done with mail from one address, or from everyone at one domain (`@x.org`).
    pub(crate) fn sender_story(&self, who: &str) -> Result<SenderStory, &'static str> {
        let who = who.trim().to_lowercase();
        // An address is matched exactly; a domain by its ending, without LIKE's wildcards.
        let (clause, value) = match who.strip_prefix('@') {
            Some(domain) => (
                "substr(lower(m.from_email), -length(?1) - 1) = '@' || ?1",
                domain.to_owned(),
            ),
            None => ("lower(m.from_email) = ?1", who.clone()),
        };
        let one = |sql: &str| -> Result<i64, &'static str> {
            self.conn
                .query_row(&sql.replace("{who}", clause), [&value], |row| {
                    row.get::<_, Option<i64>>(0)
                })
                .map(Option::unwrap_or_default)
                .map_err(failed)
        };
        let threads = one(
            "SELECT count(DISTINCT m.thread_id) FROM messages m WHERE {who} AND m.folder != 'sent'",
        )?;
        let replied = one(
            "SELECT count(DISTINCT m.thread_id) FROM messages m WHERE {who} AND m.folder != 'sent'
             AND EXISTS (SELECT 1 FROM messages s WHERE s.account = m.account
                         AND s.thread_id = m.thread_id AND s.folder = 'sent')",
        )?;
        let filed_unread = one(
            "SELECT count(*) FROM messages m WHERE {who} AND m.folder IN ('archive', 'trash') AND m.unread = 1",
        )?;
        let mut decided = Vec::new();
        let sql = "SELECT d.decision, count(DISTINCT d.thread_id) FROM decisions d
             JOIN messages m ON m.account = d.account AND m.id = d.message_id
             WHERE {who} AND d.source = 'you' AND d.undone_at IS NULL
             GROUP BY d.decision ORDER BY 2 DESC, 1"
            .replace("{who}", clause);
        let mut statement = self.conn.prepare_cached(&sql).map_err(failed)?;
        let rows = statement
            .query_map([&value], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(failed)?;
        for row in rows {
            decided.push(row.map_err(failed)?);
        }
        Ok(SenderStory {
            threads,
            replied,
            filed_unread,
            decided,
        })
    }

    /// Your latest decisions (pressed yourself, not undone), one per conversation, newest first:
    /// on mail from one address or everyone at one domain (`@x.org`) when `who` is given, else
    /// the latest `per_decision` of each decision across all mail.
    pub(crate) fn shown_decisions(
        &self,
        who: Option<&str>,
        per_decision: usize,
        limit: usize,
    ) -> Result<Vec<Shown>, &'static str> {
        let who = who.map(|w| w.trim().to_lowercase());
        let (clause, value) = match who.as_deref().map(|w| (w, w.strip_prefix('@'))) {
            Some((_, Some(domain))) => (
                "substr(lower(m.from_email), -length(?1) - 1) = '@' || ?1",
                domain.to_owned(),
            ),
            Some((address, None)) => ("lower(m.from_email) = ?1", address.to_owned()),
            None => ("?1 = ''", String::new()),
        };
        // Each conversation once (its latest decision), then each decision `per_decision` times.
        let sql = format!(
            "SELECT from_name, from_email, subject, decision FROM (
               SELECT *, row_number() OVER (PARTITION BY decision ORDER BY decided_at DESC) AS kth
               FROM (
                 SELECT m.from_name, m.from_email, m.subject, d.decision, d.decided_at,
                   row_number() OVER (PARTITION BY d.account, d.thread_id
                                      ORDER BY d.decided_at DESC, d.id DESC) AS latest
                 FROM decisions d
                 JOIN messages m ON m.account = d.account AND m.id = d.message_id
                 WHERE {clause} AND d.source = 'you' AND d.undone_at IS NULL
               ) WHERE latest = 1
             ) WHERE kth <= ?2 ORDER BY decided_at DESC LIMIT ?3"
        );
        self.conn
            .prepare_cached(&sql)
            .map_err(failed)?
            .query_map(params![value, per_decision as i64, limit as i64], |row| {
                Ok(Shown {
                    from_name: row.get(0)?,
                    from_email: row.get(1)?,
                    subject: row.get(2)?,
                    decision: row.get(3)?,
                })
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)
    }

    /// When you last sent on a conversation, if you have.
    pub(crate) fn last_sent(
        &self,
        account: &str,
        thread_id: &str,
    ) -> Result<Option<String>, &'static str> {
        self.conn
            .query_row(
                "SELECT max(date) FROM messages WHERE account = ?1 AND thread_id = ?2 AND folder = 'sent'",
                params![account, thread_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .map_err(failed)
    }

    /// A conversation's messages in Sent: `(date, recipients)` each, To and Cc lower case.
    pub(crate) fn sent_in_thread(
        &self,
        account: &str,
        thread_id: &str,
    ) -> Result<Vec<(String, Vec<String>)>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT date, to_emails, cc_emails FROM messages
                 WHERE account = ?1 AND thread_id = ?2 AND folder = 'sent' AND date IS NOT NULL",
            )
            .map_err(failed)?
            .query_map(params![account, thread_id], |row| {
                let list = |at: usize| -> rusqlite::Result<Vec<String>> {
                    let raw: String = row.get(at)?;
                    Ok(serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default())
                };
                let mut to = list(1)?;
                to.extend(list(2)?);
                Ok((
                    row.get::<_, String>(0)?,
                    to.into_iter().map(|e| e.to_lowercase()).collect(),
                ))
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)
    }

    /// Whether you took back a reply the app filed for you on any of `ids`: that conversation
    /// stays yours to decide.
    pub(crate) fn implicit_undone(
        &self,
        account: &str,
        ids: &[String],
    ) -> Result<bool, &'static str> {
        let mut statement = self
            .conn
            .prepare_cached(
                "SELECT 1 FROM decisions WHERE account = ?1 AND message_id = ?2
                   AND source = 'implicit' AND undone_at IS NOT NULL LIMIT 1",
            )
            .map_err(failed)?;
        for id in ids {
            if statement.exists(params![account, id]).map_err(failed)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The messages of a conversation dated after `after`: `(folder, from_email)` each.
    pub(crate) fn later_in_thread(
        &self,
        account: &str,
        thread_id: &str,
        after: &str,
    ) -> Result<Vec<(String, String)>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT folder, lower(from_email) FROM messages
                 WHERE account = ?1 AND thread_id = ?2 AND date > ?3",
            )
            .map_err(failed)?
            .query_map(params![account, thread_id, after], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)
    }

    /// The Message-IDs (bare, lowercased) of replies sent from Triage, whose follow-up was chosen
    /// with the send.
    pub(crate) fn triage_replies(
        &self,
        account: &str,
    ) -> Result<std::collections::HashSet<String>, &'static str> {
        let rows = self
            .conn
            .prepare_cached(
                "SELECT DISTINCT json_extract(detail, '$.messageId') FROM decisions
                 WHERE account = ?1 AND decision = 'reply' AND undone_at IS NULL
                   AND json_extract(detail, '$.messageId') IS NOT NULL",
            )
            .map_err(failed)?
            .query_map(params![account], |row| row.get::<_, String>(0))
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(rows
            .into_iter()
            .map(|m| {
                m.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_ascii_lowercase()
            })
            .collect())
    }

    /// Sent messages whose follow-up was decided (any `followup-*` decision not undone).
    pub(crate) fn follow_ups_decided(
        &self,
        account: &str,
    ) -> Result<std::collections::HashSet<String>, &'static str> {
        let rows = self
            .conn
            .prepare_cached(
                "SELECT DISTINCT message_id FROM decisions
                 WHERE account = ?1 AND decision LIKE 'followup-%' AND undone_at IS NULL",
            )
            .map_err(failed)?
            .query_map(params![account], |row| row.get::<_, String>(0))
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(rows.into_iter().collect())
    }

    /// Messages of `folder` dated from `since` that the ledger has not read, newest first.
    pub(crate) fn ledger_unread(
        &self,
        account: &str,
        folder: &str,
        since: &str,
        limit: usize,
    ) -> Result<Vec<Message>, &'static str> {
        let ids: Vec<String> = self
            .conn
            .prepare_cached(
                "SELECT m.id FROM messages m
                 WHERE m.account = ?1 AND m.folder = ?2 AND m.date >= ?3
                   AND NOT EXISTS (SELECT 1 FROM commitment_reads r
                                   WHERE r.account = m.account AND r.message_id = m.id)
                 ORDER BY m.date DESC LIMIT ?4",
            )
            .map_err(failed)?
            .query_map(params![account, folder, since, limit as i64], |row| {
                row.get(0)
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        let mut found = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(m) = self.message(account, &id)? {
                found.push(m);
            }
        }
        Ok(found)
    }

    /// Puts the promises found in one message in the ledger and marks it read, once: a message
    /// read before adds nothing. Answers whether it was new.
    /// The TLDR kept for a message, if it has been read.
    pub(crate) fn brief(
        &self,
        account: &str,
        message_id: &str,
    ) -> Result<Option<Brief>, &'static str> {
        self.conn
            .query_row(
                "SELECT ask, changed, replies, decision, why FROM briefs
                 WHERE account = ?1 AND message_id = ?2",
                params![account, message_id],
                |row| {
                    let replies: String = row.get(2)?;
                    Ok(Brief {
                        ask: row.get(0)?,
                        changed: row.get(1)?,
                        replies: serde_json::from_str(&replies).unwrap_or_default(),
                        decision: row.get(3)?,
                        why: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    /// Keeps a message's TLDR; a later read replaces it.
    pub(crate) fn save_brief(
        &self,
        account: &str,
        message_id: &str,
        brief: &Brief,
    ) -> Result<(), &'static str> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO briefs (account, message_id, ask, changed, replies, decision,
                                                why, read_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    account,
                    message_id,
                    brief.ask,
                    brief.changed,
                    serde_json::to_string(&brief.replies).map_err(failed)?,
                    brief.decision,
                    brief.why,
                    now()
                ],
            )
            .map(|_| ())
            .map_err(failed)
    }

    pub(crate) fn save_commitments(
        &mut self,
        account: &str,
        message: &Message,
        found: &[Found],
    ) -> Result<bool, &'static str> {
        let tx = self.conn.transaction().map_err(failed)?;
        let at = now();
        let new = tx
            .execute(
                "INSERT OR IGNORE INTO commitment_reads (account, message_id, found, read_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![account, message.id, found.len() as i64, at],
            )
            .map_err(failed)?
            == 1;
        if new {
            let mut put = tx
                .prepare_cached(
                    "INSERT INTO commitments (account, thread_id, message_id, direction, who, what,
                                              due_at, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .map_err(failed)?;
            for f in found {
                put.execute(params![
                    account,
                    message.thread_id,
                    message.id,
                    f.direction,
                    f.who,
                    f.what,
                    f.due_at,
                    at
                ])
                .map_err(failed)?;
            }
        }
        tx.commit().map_err(failed)?;
        Ok(new)
    }

    /// A mailbox's open promises, and those closed since `closed_since`: due first, undated last.
    pub(crate) fn commitments(
        &self,
        account: &str,
        closed_since: &str,
    ) -> Result<Vec<Commitment>, &'static str> {
        self.conn
            .prepare_cached(&format!(
                "SELECT {COMMITMENT_COLUMNS} FROM commitments c
                 LEFT JOIN messages m ON m.account = c.account AND m.id = c.message_id
                 WHERE c.account = ?1 AND (c.status = 'open' OR c.closed_at >= ?2)
                 ORDER BY c.due_at IS NULL, c.due_at, c.created_at, c.id"
            ))
            .map_err(failed)?
            .query_map(params![account, closed_since], commitment_row)
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn commitment(
        &self,
        account: &str,
        id: i64,
    ) -> Result<Option<Commitment>, &'static str> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {COMMITMENT_COLUMNS} FROM commitments c
                     LEFT JOIN messages m ON m.account = c.account AND m.id = c.message_id
                     WHERE c.account = ?1 AND c.id = ?2"
                ),
                params![account, id],
                commitment_row,
            )
            .optional()
            .map_err(failed)
    }

    /// Sets a promise's status (`open`, `done` or `dropped`) and due date.
    pub(crate) fn set_commitment(
        &self,
        account: &str,
        id: i64,
        status: &str,
        due_at: Option<&str>,
    ) -> Result<bool, &'static str> {
        let closed = (status != "open").then(now);
        Ok(self
            .conn
            .execute(
                "UPDATE commitments SET status = ?3, due_at = ?4, closed_at = ?5
                 WHERE account = ?1 AND id = ?2",
                params![account, id, status, due_at, closed],
            )
            .map_err(failed)?
            == 1)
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

/// One decision's pre-triage setting: piles from `pile_at`, filed without you from `auto_at` when
/// `automatic`.

/// What you have done with a sender's mail: their conversations, those you replied in, those
/// filed without being opened, and your own decisions, by conversation, most first.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SenderStory {
    pub threads: i64,
    pub replied: i64,
    pub filed_unread: i64,
    pub decided: Vec<(String, i64)>,
}

/// One of your decisions, shown to the classifier as an example of how you treat mail.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    pub from_name: String,
    pub from_email: String,
    pub subject: String,
    pub decision: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Setting {
    pub decision: String,
    pub automatic: bool,
    pub auto_at: f64,
    pub pile_at: f64,
}

/// A decision the runner or a sender rule took, for the Auto-triaged list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Taken {
    pub id: i64,
    pub account: String,
    pub thread_id: String,
    pub message_id: String,
    pub decision: String,
    pub source: String,
    pub confidence: Option<f64>,
    pub decided_at: String,
    pub undone: bool,
    pub subject: String,
    pub from_email: String,
    pub from_name: String,
}

/// A newsletter kept for the Daily Digest.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DigestItem {
    pub account: String,
    pub message_id: String,
    pub thread_id: String,
    pub from_email: String,
    pub from_name: String,
    pub subject: String,
    pub date: Option<String>,
    pub text: String,
    pub links: Vec<String>,
}

/// One message of an order: what it said about the order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Order {
    pub account: String,
    pub message_id: String,
    pub thread_id: String,
    pub merchant: String,
    pub order_no: String,
    pub status: String,
    pub item: String,
    pub carrier: String,
    pub tracking: String,
    pub amount: String,
    pub expected: Option<String>,
    pub date: Option<String>,
    pub subject: String,
    pub business: Option<bool>,
}

impl Store {
    /// The settings changed from their defaults.
    pub(crate) fn settings(&self) -> Result<Vec<Setting>, &'static str> {
        self.conn
            .prepare_cached("SELECT decision, automatic, auto_at, pile_at FROM automation")
            .map_err(failed)?
            .query_map([], |row| {
                Ok(Setting {
                    decision: row.get(0)?,
                    automatic: row.get(1)?,
                    auto_at: row.get(2)?,
                    pile_at: row.get(3)?,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn set_setting(&self, setting: &Setting) -> Result<(), &'static str> {
        self.conn
            .execute(
                "INSERT INTO automation (decision, automatic, auto_at, pile_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (decision) DO UPDATE SET automatic = excluded.automatic,
                     auto_at = excluded.auto_at, pile_at = excluded.pile_at,
                     updated_at = excluded.updated_at",
                params![
                    setting.decision,
                    setting.automatic,
                    setting.auto_at,
                    setting.pile_at,
                    now()
                ],
            )
            .map(|_| ())
            .map_err(failed)
    }

    /// What the runner and sender rules decided since `since`, newest first, with each message's
    /// subject and sender.
    pub(crate) fn taken(&self, since: &str) -> Result<Vec<Taken>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT d.id, d.account, d.thread_id, d.message_id, d.decision, d.source, d.confidence,
                        d.decided_at, d.undone_at IS NOT NULL, coalesce(m.subject, ''),
                        coalesce(m.from_email, ''), coalesce(m.from_name, '')
                 FROM decisions d
                 LEFT JOIN messages m ON m.account = d.account AND m.id = d.message_id
                 WHERE d.source IN ('auto', 'rule', 'implicit') AND d.decided_at >= ?1
                 ORDER BY d.id DESC LIMIT 1000",
            )
            .map_err(failed)?
            .query_map(params![since], |row| {
                Ok(Taken {
                    id: row.get(0)?,
                    account: row.get(1)?,
                    thread_id: row.get(2)?,
                    message_id: row.get(3)?,
                    decision: row.get(4)?,
                    source: row.get(5)?,
                    confidence: row.get(6)?,
                    decided_at: row.get(7)?,
                    undone: row.get(8)?,
                    subject: row.get(9)?,
                    from_email: row.get(10)?,
                    from_name: row.get(11)?,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Per decision, the conversations the runner filed since `since`, and how many of them you
    /// took back.
    pub(crate) fn corrections(
        &self,
        since: &str,
    ) -> Result<std::collections::HashMap<String, (i64, i64)>, &'static str> {
        let rows: Vec<(String, i64, i64)> = self
            .conn
            .prepare_cached(
                "SELECT decision, count(DISTINCT account || ' ' || thread_id),
                        count(DISTINCT CASE WHEN undone_at IS NOT NULL THEN account || ' ' || thread_id END)
                 FROM decisions WHERE source = 'auto' AND decided_at >= ?1 GROUP BY decision",
            )
            .map_err(failed)?
            .query_map(params![since], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        Ok(rows.into_iter().map(|(d, a, u)| (d, (a, u))).collect())
    }

    /// Notes that you were told about a message, once per kind: answers whether this is the first
    /// time.
    pub(crate) fn notice(
        &self,
        account: &str,
        message_id: &str,
        kind: &str,
        detail: &str,
    ) -> Result<bool, &'static str> {
        self.conn
            .execute(
                "INSERT INTO notices (account, message_id, kind, detail, noticed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
                params![account, message_id, kind, detail, now()],
            )
            .map(|n| n == 1)
            .map_err(failed)
    }

    /// Keeps a newsletter for the next Digest; a message kept already is kept as it was.
    pub(crate) fn put_digest_item(&self, item: &DigestItem) -> Result<(), &'static str> {
        self.conn
            .execute(
                "INSERT INTO digest_items (account, message_id, thread_id, from_email, from_name,
                     subject, date, text, links, captured_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) ON CONFLICT DO NOTHING",
                params![
                    item.account,
                    item.message_id,
                    item.thread_id,
                    item.from_email,
                    item.from_name,
                    item.subject,
                    item.date,
                    item.text,
                    serde_json::to_string(&item.links).map_err(failed)?,
                    now()
                ],
            )
            .map(|_| ())
            .map_err(failed)
    }

    /// The newsletters no Digest has taken yet, oldest first.
    pub(crate) fn pending_digest(&self) -> Result<Vec<DigestItem>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT account, message_id, thread_id, from_email, from_name, subject, date, text, links
                 FROM digest_items WHERE digest_id IS NULL ORDER BY coalesce(date, captured_at) LIMIT 200",
            )
            .map_err(failed)?
            .query_map([], |row| {
                let links: String = row.get(8)?;
                Ok(DigestItem {
                    account: row.get(0)?,
                    message_id: row.get(1)?,
                    thread_id: row.get(2)?,
                    from_email: row.get(3)?,
                    from_name: row.get(4)?,
                    subject: row.get(5)?,
                    date: row.get(6)?,
                    text: row.get(7)?,
                    links: serde_json::from_str(&links).unwrap_or_default(),
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Keeps a built Digest and marks the newsletters it took; answers its id.
    pub(crate) fn save_digest(
        &mut self,
        body: &serde_json::Value,
        items: &[(String, String)],
    ) -> Result<i64, &'static str> {
        let tx = self.conn.transaction().map_err(failed)?;
        tx.execute(
            "INSERT INTO digests (built_at, body) VALUES (?1, ?2)",
            params![now(), body.to_string()],
        )
        .map_err(failed)?;
        let id = tx.last_insert_rowid();
        {
            let mut take = tx
                .prepare_cached(
                    "UPDATE digest_items SET digest_id = ?3 WHERE account = ?1 AND message_id = ?2",
                )
                .map_err(failed)?;
            for (account, message) in items {
                take.execute(params![account, message, id])
                    .map_err(failed)?;
            }
        }
        tx.commit().map_err(failed)?;
        Ok(id)
    }

    /// The latest Digests, newest first: `(id, built_at, body, opened)`.
    pub(crate) fn digests(
        &self,
        limit: i64,
    ) -> Result<Vec<(i64, String, serde_json::Value, bool)>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT id, built_at, body, opened_at IS NOT NULL FROM digests ORDER BY id DESC LIMIT ?1",
            )
            .map_err(failed)?
            .query_map(params![limit], |row| {
                let body: String = row.get(2)?;
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    serde_json::from_str(&body).unwrap_or_default(),
                    row.get(3)?,
                ))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn digest_opened(&self, id: i64) -> Result<(), &'static str> {
        self.conn
            .execute(
                "UPDATE digests SET opened_at = ?2 WHERE id = ?1 AND opened_at IS NULL",
                params![id, now()],
            )
            .map(|_| ())
            .map_err(failed)
    }

    /// Sets or clears one vote on a Digest item.
    pub(crate) fn vote(
        &self,
        digest: i64,
        item: i64,
        vote: &str,
        topic: &str,
        sources: &[String],
        on: bool,
    ) -> Result<(), &'static str> {
        if on {
            self.conn.execute(
                "INSERT INTO digest_votes (digest_id, item, vote, topic, sources, voted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
                params![
                    digest,
                    item,
                    vote,
                    topic,
                    serde_json::to_string(sources).map_err(failed)?,
                    now()
                ],
            )
        } else {
            self.conn.execute(
                "DELETE FROM digest_votes WHERE digest_id = ?1 AND item = ?2 AND vote = ?3",
                params![digest, item, vote],
            )
        }
        .map(|_| ())
        .map_err(failed)
    }

    /// Every vote: `(digest, item, vote, topic, sources)`.
    pub(crate) fn votes(
        &self,
    ) -> Result<Vec<(i64, i64, String, String, Vec<String>)>, &'static str> {
        self.conn
            .prepare_cached("SELECT digest_id, item, vote, topic, sources FROM digest_votes")
            .map_err(failed)?
            .query_map([], |row| {
                let sources: String = row.get(4)?;
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    serde_json::from_str(&sources).unwrap_or_default(),
                ))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Keeps what one message said about an order, replacing what was read from it before (a
    /// Business mark stays).
    pub(crate) fn put_order(&self, order: &Order) -> Result<(), &'static str> {
        self.conn
            .execute(
                "INSERT INTO orders (account, message_id, thread_id, merchant, order_no, status, item,
                     carrier, tracking, amount, expected, date, subject, business, captured_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT (account, message_id) DO UPDATE SET merchant = excluded.merchant,
                     order_no = excluded.order_no, status = excluded.status, item = excluded.item,
                     carrier = excluded.carrier, tracking = excluded.tracking,
                     amount = excluded.amount, expected = excluded.expected",
                params![
                    order.account,
                    order.message_id,
                    order.thread_id,
                    order.merchant,
                    order.order_no,
                    order.status,
                    order.item,
                    order.carrier,
                    order.tracking,
                    order.amount,
                    order.expected,
                    order.date,
                    order.subject,
                    order.business,
                    now()
                ],
            )
            .map(|_| ())
            .map_err(failed)
    }

    /// Order messages since `since`, oldest first.
    pub(crate) fn orders(&self, since: &str) -> Result<Vec<Order>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT account, message_id, thread_id, merchant, order_no, status, item, carrier,
                        tracking, amount, expected, date, subject, business
                 FROM orders WHERE coalesce(date, captured_at) >= ?1
                 ORDER BY coalesce(date, captured_at) LIMIT 2000",
            )
            .map_err(failed)?
            .query_map(params![since], |row| {
                Ok(Order {
                    account: row.get(0)?,
                    message_id: row.get(1)?,
                    thread_id: row.get(2)?,
                    merchant: row.get(3)?,
                    order_no: row.get(4)?,
                    status: row.get(5)?,
                    item: row.get(6)?,
                    carrier: row.get(7)?,
                    tracking: row.get(8)?,
                    amount: row.get(9)?,
                    expected: row.get(10)?,
                    date: row.get(11)?,
                    subject: row.get(12)?,
                    business: row.get(13)?,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Marks messages' receipts as business or not, or clears the mark.
    pub(crate) fn set_business(
        &self,
        account: &str,
        ids: &[String],
        business: Option<bool>,
    ) -> Result<(), &'static str> {
        for id in ids {
            self.conn
                .execute(
                    "UPDATE orders SET business = ?3 WHERE account = ?1 AND message_id = ?2",
                    params![account, id, business],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    /// Keeps a trip's end, a later end from a later message winning; `dated` says it came from
    /// the travel dates rather than the default after arrival.
    pub(crate) fn put_trip(
        &self,
        account: &str,
        thread_id: &str,
        ends_on: &str,
        dated: bool,
        subject: &str,
    ) -> Result<(), &'static str> {
        self.conn
            .execute(
                "INSERT INTO trips (account, thread_id, ends_on, dated, subject) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (account, thread_id) DO UPDATE SET
                     ends_on = CASE WHEN excluded.dated > trips.dated OR
                                    (excluded.dated = trips.dated AND excluded.ends_on > trips.ends_on)
                               THEN excluded.ends_on ELSE trips.ends_on END,
                     dated = max(trips.dated, excluded.dated),
                     archived_at = NULL",
                params![account, thread_id, ends_on, dated, subject],
            )
            .map(|_| ())
            .map_err(failed)
    }

    /// Trips that ended before `today` and are not archived yet: `(account, thread, subject)`.
    pub(crate) fn trips_over(
        &self,
        today: &str,
    ) -> Result<Vec<(String, String, String)>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT account, thread_id, subject FROM trips
                 WHERE archived_at IS NULL AND ends_on < ?1 ORDER BY ends_on",
            )
            .map_err(failed)?
            .query_map(params![today], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Every trip not yet archived: `(account, thread, ends_on, dated, subject)`.
    pub(crate) fn trips(
        &self,
    ) -> Result<Vec<(String, String, String, bool, String)>, &'static str> {
        self.conn
            .prepare_cached(
                "SELECT account, thread_id, ends_on, dated, subject FROM trips
                 WHERE archived_at IS NULL ORDER BY ends_on",
            )
            .map_err(failed)?
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn trip_archived(&self, account: &str, thread_id: &str) -> Result<(), &'static str> {
        self.conn
            .execute(
                "UPDATE trips SET archived_at = ?3 WHERE account = ?1 AND thread_id = ?2",
                params![account, thread_id, now()],
            )
            .map(|_| ())
            .map_err(failed)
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
    fn a_conversations_sent_mail_is_read_with_its_recipients_and_an_undone_filing_is_remembered() {
        let mut store = Store::open_at(&scratch("sent-in-thread")).unwrap();
        let account = "m365:me@example.org";
        let mut reply = message("s1", "Re: Plan");
        reply.date = Some("2026-12-15T00:21:18.000Z".into());
        reply.to = vec!["Deb@Client.example".into()];
        reply.cc = vec!["team@example.org".into()];
        store.put_messages(account, "sent", &[reply]).unwrap();
        store
            .put_messages(account, "inbox", &[message("i1", "Plan")])
            .unwrap();
        assert_eq!(
            store.sent_in_thread(account, "t1").unwrap(),
            [(
                "2026-12-15T00:21:18.000Z".to_owned(),
                vec![
                    "deb@client.example".to_owned(),
                    "team@example.org".to_owned()
                ]
            )]
        );
        assert!(store.sent_in_thread(account, "t2").unwrap().is_empty());

        let ids = ["i1".to_owned()];
        let filed = store
            .record(
                account,
                "t1",
                "reply",
                "implicit",
                &[("i1".into(), serde_json::json!({}))],
            )
            .unwrap();
        assert!(!store.implicit_undone(account, &ids).unwrap());
        store.set_undone(&filed).unwrap();
        assert!(store.implicit_undone(account, &ids).unwrap());
        // Your own decision taken back is not the app's filing taken back.
        let mut other = Store::open_at(&scratch("sent-in-thread-yours")).unwrap();
        let yours = other
            .record(
                account,
                "t1",
                "done",
                "you",
                &[("i1".into(), serde_json::json!({}))],
            )
            .unwrap();
        other.set_undone(&yours).unwrap();
        assert!(!other.implicit_undone(account, &ids).unwrap());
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
        // The store as it was is kept beside it, once.
        let backup = path.with_file_name("triage.sqlite3.v1-backup");
        let old = Connection::open(&backup).unwrap();
        let version: i64 = old
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 1);
    }

    #[test]
    fn notices_digest_orders_and_trips_are_kept_once_and_read_back() {
        let mut store = Store::open_at(&scratch("v3")).unwrap();
        assert!(
            store
                .notice("a", "m1", "exception", "Flight cancelled")
                .unwrap()
        );
        assert!(!store.notice("a", "m1", "exception", "again").unwrap());
        assert!(store.notice("a", "m1", "watch", "").unwrap());

        let item = DigestItem {
            account: "a".into(),
            message_id: "n1".into(),
            thread_id: "t".into(),
            subject: "Weekly".into(),
            text: "News".into(),
            links: vec!["https://example.org/x".into()],
            ..DigestItem::default()
        };
        store.put_digest_item(&item).unwrap();
        store.put_digest_item(&item).unwrap();
        assert_eq!(store.pending_digest().unwrap(), [item.clone()]);
        let id = store
            .save_digest(
                &serde_json::json!({"topics": []}),
                &[("a".into(), "n1".into())],
            )
            .unwrap();
        assert!(store.pending_digest().unwrap().is_empty());
        assert_eq!(store.digests(5).unwrap()[0].0, id);
        store
            .vote(id, 0, "up", "AI", &["Weekly".into()], true)
            .unwrap();
        assert_eq!(store.votes().unwrap().len(), 1);
        store.vote(id, 0, "up", "AI", &[], false).unwrap();
        assert!(store.votes().unwrap().is_empty());

        let mut order = Order {
            account: "a".into(),
            message_id: "o1".into(),
            thread_id: "t".into(),
            merchant: "Shop".into(),
            status: "ordered".into(),
            date: Some("2026-12-01T10:00:00Z".into()),
            ..Order::default()
        };
        store.put_order(&order).unwrap();
        store.set_business("a", &["o1".into()], Some(true)).unwrap();
        order.status = "shipped".into();
        store.put_order(&order).unwrap();
        let found = store.orders("2026-11-01").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].status, "shipped");
        assert_eq!(found[0].business, Some(true));

        // A dated end wins over the default, and a later dated end over an earlier one.
        store
            .put_trip("a", "trip", "2026-12-20", false, "Hotel")
            .unwrap();
        store
            .put_trip("a", "trip", "2026-12-10", true, "Hotel")
            .unwrap();
        store
            .put_trip("a", "trip", "2026-12-08", true, "Hotel")
            .unwrap();
        store
            .put_trip("a", "trip", "2026-12-30", false, "Hotel")
            .unwrap();
        assert!(store.trips_over("2026-12-10").unwrap().is_empty());
        assert_eq!(
            store.trips_over("2026-12-11").unwrap(),
            [("a".into(), "trip".into(), "Hotel".into())]
        );
        store.trip_archived("a", "trip").unwrap();
        assert!(store.trips_over("2026-12-31").unwrap().is_empty());

        let setting = Setting {
            decision: "noise".into(),
            automatic: true,
            auto_at: 0.95,
            pile_at: 0.7,
        };
        store.set_setting(&setting).unwrap();
        assert_eq!(store.settings().unwrap(), [setting]);
    }

    #[test]
    fn a_version_three_store_takes_openai_verdicts_kept_per_basis_until_forgotten() {
        let path = scratch("v3-verdicts");
        {
            let conn = Connection::open(&path).unwrap();
            for step in &SCHEMA[..3] {
                conn.execute_batch(step).unwrap();
            }
            conn.pragma_update(None, "user_version", 3).unwrap();
            conn.execute(
                "INSERT INTO sender_rules (pattern, rule, created_at) VALUES ('a@x.org', 'digest', 'then')",
                [],
            )
            .unwrap();
        }
        let mut store = Store::open_at(&path).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA.len());
        assert_eq!(store.rules().unwrap().len(), 1);
        assert!(path.with_file_name("triage.sqlite3.v3-backup").exists());

        let read = |m: &str, d: &str, p: f64| (m.to_owned(), d.to_owned(), p);
        store
            .save_verdicts(
                "a",
                "b1",
                &[read("m1", "noise", 0.99), read("m2", "order", 0.8)],
            )
            .unwrap();
        store
            .save_verdicts("b", "b1", &[read("m1", "reply", 0.7)])
            .unwrap();
        let mut a = store.verdicts("a", "b1").unwrap();
        a.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(a, [read("m1", "noise", 0.99), read("m2", "order", 0.8)]);
        // Read again, the newer verdict wins.
        store
            .save_verdicts("a", "b1", &[read("m2", "travel", 0.6)])
            .unwrap();
        assert!(
            store
                .verdicts("a", "b1")
                .unwrap()
                .contains(&read("m2", "travel", 0.6))
        );
        // Verdicts read against other rules are not used, and go when new ones are kept.
        assert!(store.verdicts("a", "b2").unwrap().is_empty());
        store
            .save_verdicts("a", "b2", &[read("m3", "done", 0.9)])
            .unwrap();
        assert!(store.verdicts("a", "b1").unwrap().is_empty());
        assert!(store.verdicts("b", "b1").unwrap().is_empty());
        assert_eq!(
            store.verdicts("a", "b2").unwrap(),
            [read("m3", "done", 0.9)]
        );
        assert_eq!(store.forget_verdicts().unwrap(), 1);
        assert!(store.verdicts("a", "b2").unwrap().is_empty());
    }

    #[test]
    fn a_senders_story_counts_their_conversations_replies_unread_filing_and_your_decisions() {
        let mut store = Store::open_at(&scratch("story")).unwrap();
        let account = "m365:me@example.org";
        let mail = |id: &str, thread: &str, who: &str, unread: bool| Message {
            thread_id: thread.into(),
            from_email: who.into(),
            unread,
            ..message(id, "s")
        };
        store
            .put_messages(
                account,
                "archive",
                &[
                    mail("1", "a", "Ann@Shop.example", false),
                    mail("2", "b", "ann@shop.example", true),
                    mail("3", "c", "deals@shop.example", true),
                    mail("4", "d", "x@notshop.example", true),
                ],
            )
            .unwrap();
        let mut sent = mail("5", "a", "me@example.org", false);
        sent.to = vec!["ANN@shop.example".into()];
        store.put_messages(account, "sent", &[sent]).unwrap();
        store
            .record(
                account,
                "b",
                "done",
                "you",
                &[("2".into(), serde_json::json!({}))],
            )
            .unwrap();
        store
            .record(
                account,
                "c",
                "noise",
                "implicit",
                &[("3".into(), serde_json::json!({}))],
            )
            .unwrap();
        let ann = store.sender_story("ann@shop.example").unwrap();
        assert_eq!(
            ann,
            SenderStory {
                threads: 2,
                replied: 1,
                filed_unread: 1,
                decided: vec![("done".into(), 1)],
            }
        );
        let shop = store.sender_story("@shop.example").unwrap();
        assert_eq!((shop.threads, shop.filed_unread), (3, 2));
        assert_eq!(
            store.sender_story("nobody@else.example").unwrap(),
            SenderStory::default()
        );
        assert!(store.written_to().unwrap().contains("ann@shop.example"));
    }

    #[test]
    fn examples_are_your_own_latest_decisions_one_per_conversation() {
        let mut store = Store::open_at(&scratch("examples")).unwrap();
        let account = "m365:me@example.org";
        let mail = |id: &str, thread: &str, who: &str, subject: &str| Message {
            thread_id: thread.into(),
            from_email: who.into(),
            from_name: "N".into(),
            subject: subject.into(),
            ..message(id, "s")
        };
        store
            .put_messages(
                account,
                "inbox",
                &[
                    mail("1", "a", "ann@shop.example", "Sale"),
                    mail("2", "b", "ann@shop.example", "Your order"),
                    mail("3", "c", "bob@shop.example", "Invoice"),
                    mail("4", "d", "zed@else.example", "Hello"),
                    mail("5", "e", "zed@else.example", "Again"),
                    mail("6", "f", "amy@else.example", "Promo"),
                ],
            )
            .unwrap();
        let mut decide = |thread: &str, id: &str, decision: &str, source: &str| {
            store
                .record(
                    account,
                    thread,
                    decision,
                    source,
                    &[(id.into(), serde_json::json!({}))],
                )
                .unwrap()
        };
        decide("a", "1", "reply", "you");
        decide("a", "1", "noise", "you"); // changed your mind: the later one counts
        decide("b", "2", "order", "you");
        decide("c", "3", "bill", "you");
        decide("d", "4", "reply", "auto"); // not yours
        let undone = decide("e", "5", "noise", "you");
        decide("f", "6", "noise", "you");
        store
            .conn
            .execute(
                "UPDATE decisions SET undone_at = 'x' WHERE id = ?1",
                [undone[0]],
            )
            .unwrap();
        let ex = |e: &Shown| (e.subject.clone(), e.decision.clone());
        let ann: Vec<_> = store
            .shown_decisions(Some("Ann@shop.example"), 9, 9)
            .unwrap()
            .iter()
            .map(ex)
            .collect();
        assert_eq!(ann.len(), 2);
        assert!(ann.contains(&("Sale".into(), "noise".into())));
        assert!(ann.contains(&("Your order".into(), "order".into())));
        assert_eq!(
            store
                .shown_decisions(Some("@shop.example"), 9, 9)
                .unwrap()
                .len(),
            3
        );
        assert!(
            store
                .shown_decisions(Some("zed@else.example"), 9, 9)
                .unwrap()
                .is_empty()
        );
        // Across all mail: at most one of each decision here.
        let all: Vec<_> = store
            .shown_decisions(None, 1, 9)
            .unwrap()
            .iter()
            .map(|e| e.decision.clone())
            .collect();
        let mut sorted = all.clone();
        sorted.sort();
        assert_eq!(sorted, ["bill", "noise", "order"]);
        assert_eq!(store.shown_decisions(None, 9, 2).unwrap().len(), 2);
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

    #[test]
    fn the_ledger_reads_each_message_once_and_keeps_its_promises_until_closed() {
        let mut store = Store::open_at(&scratch("ledger")).unwrap();
        let account = "m365:me@example.org";
        let sent = Message {
            date: Some("2026-12-07T10:00:00.000Z".into()),
            ..message("s1", "Quote")
        };
        let old = Message {
            date: Some("2026-11-01T10:00:00.000Z".into()),
            ..message("s0", "Old")
        };
        store
            .put_messages(account, "sent", &[sent.clone(), old])
            .unwrap();
        let since = "2026-11-24T00:00:00Z";
        let unread = store.ledger_unread(account, "sent", since, 10).unwrap();
        assert_eq!(
            unread.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["s1"]
        );

        let promise = Found {
            direction: "owe".into(),
            who: "Bob".into(),
            what: "Send the revised quote".into(),
            due_at: Some("2026-12-10T17:00:00Z".into()),
        };
        assert!(
            store
                .save_commitments(account, &sent, &[promise.clone()])
                .unwrap()
        );
        // Read again (a second pass racing the first): nothing is added twice.
        assert!(!store.save_commitments(account, &sent, &[promise]).unwrap());
        assert!(
            store
                .ledger_unread(account, "sent", since, 10)
                .unwrap()
                .is_empty()
        );

        let open = store.commitments(account, "2026-12-01T00:00:00Z").unwrap();
        assert_eq!(open.len(), 1);
        let c = &open[0];
        assert_eq!(
            (c.direction.as_str(), c.who.as_str(), c.status.as_str()),
            ("owe", "Bob", "open")
        );
        assert_eq!((c.subject.as_str(), c.thread_id.as_str()), ("Quote", "t1"));
        assert_eq!(c.source_date.as_deref(), Some("2026-12-07T10:00:00.000Z"));

        assert!(
            store
                .set_commitment(account, c.id, "done", c.due_at.as_deref())
                .unwrap()
        );
        let done = store.commitment(account, c.id).unwrap().unwrap();
        assert!(done.closed_at.is_some());
        // Closed before `closed_since`: no longer listed.
        assert!(
            store
                .commitments(account, "2999-01-01T00:00:00Z")
                .unwrap()
                .is_empty()
        );
        assert!(store.set_commitment(account, c.id, "open", None).unwrap());
        let reopened = store.commitment(account, c.id).unwrap().unwrap();
        assert_eq!(
            (
                reopened.status.as_str(),
                reopened.due_at,
                reopened.closed_at
            ),
            ("open", None, None)
        );
        assert!(
            !store
                .set_commitment("m365:other@example.org", c.id, "done", None)
                .unwrap()
        );
    }
}
