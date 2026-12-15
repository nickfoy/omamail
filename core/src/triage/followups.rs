//! Follow-ups on sent mail (docs/TRIAGE.md, "Sent follow-ups"). A sent message is followed up by
//! its Outlook category (`Waiting` on them, or `Owe` them) and a flag with the due date, so the
//! phone shows the same.
//!
//! - `followUps {accountId}` lists the open follow-ups and the recent sends that have none yet
//!   (sent outside Triage, or before it), after clearing what has been answered: a `Waiting`
//!   clears when anyone writes on the conversation after it (they replied, or you wrote again and
//!   the newer send takes over), an `Owe` when you write on it again. A cleared follow-up is
//!   recorded as `followup-cleared` (`source: auto`), so it shows in Auto-triaged with Undo.
//!   Answers `{open: [Item], unset: [Item], cleared: [Item], deadlines}`, `Item` being
//!   `{id, threadId, subject, to, kind, due, sentAt, reason?}`; an unset one also carries the
//!   ledger's `suggestion` (`{kind, due, what}` or null).
//! - `followUpSet {accountId, threadId, id, kind, due?}` sets one: `waiting` or `owe` with `due`
//!   (also how one is extended), `done` (cleared), or `none` (this send needs none). Answers
//!   `{succeededIds, failedIds, decisionIds, error}`; `triage.undo` takes it back.
//!
//! The runner sweeps too, so a reply clears its follow-up within minutes. Nothing here sends.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

use super::queue::{account, follow_up, modify, only};
use super::store::{Commitment, Message, Store};

const INVALID: &str = "invalid_params";
const PAGE: u64 = 100;
/// The pages of flagged sent mail read: follow-ups are few, but a busy mailbox flags other mail.
const FLAGGED_PAGES: usize = 5;
/// How far back a send without a follow-up is offered.
const SENT_DAYS: i64 = 7;
const STATES: [&str; 2] = ["Waiting", "Owe"];

/// A page or more of one folder's summaries, newest first.
pub(super) async fn list(
    account: &str,
    query: &str,
    pages: usize,
) -> Result<Vec<Value>, &'static str> {
    let mut summaries = Vec::new();
    let mut token = String::new();
    for _ in 0..pages {
        let listing = crate::providers::m365::call(
            "m365.list",
            &json!({"accountId": account, "query": query, "limit": PAGE, "pageToken": token}),
        )
        .await?;
        let now = Utc::now().timestamp_millis();
        summaries.extend(
            listing["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| crate::message::content::summarize(row, now).ok()),
        );
        token = listing["page"]["nextPageToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if token.is_empty() {
            break;
        }
    }
    Ok(summaries)
}

/// Which follow-up a sent message carries, if any.
pub(super) fn kind_of(m: &Message) -> Option<&'static str> {
    if m.flag_status != "flagged" {
        return None;
    }
    if m.categories
        .iter()
        .any(|c| c.eq_ignore_ascii_case("Waiting"))
    {
        Some("waiting")
    } else if m.categories.iter().any(|c| c.eq_ignore_ascii_case("Owe")) {
        Some("owe")
    } else {
        None
    }
}

/// Its categories without the follow-up ones, plus `add`.
fn categories(m: &Message, add: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = m
        .categories
        .iter()
        .filter(|c| !STATES.iter().any(|s| c.eq_ignore_ascii_case(s)))
        .cloned()
        .collect();
    names.extend(add.map(str::to_owned));
    names
}

/// Why a follow-up on a message sent at `sent` is over, from the conversation's later messages
/// (`(folder, from)`), or `None` while it stands.
pub(super) fn answered(kind: &str, me: &str, later: &[(String, String)]) -> Option<&'static str> {
    let theirs = later
        .iter()
        .any(|(folder, from)| folder != "sent" && !from.eq_ignore_ascii_case(me));
    let mine = later.iter().any(|(folder, _)| folder == "sent");
    match kind {
        "waiting" if theirs => Some("They replied"),
        "waiting" if mine => Some("You wrote again"),
        "owe" if mine => Some("You wrote again"),
        _ => None,
    }
}

fn due_of(m: &Message) -> Value {
    follow_up("flagged", m.flag_due.as_deref())["due"].clone()
}

fn item(m: &Message, kind: Option<&str>, reason: Option<&str>) -> Value {
    json!({
        "id": m.id, "threadId": m.thread_id, "subject": m.subject, "to": m.to,
        "kind": kind, "due": if kind.is_some() { due_of(m) } else { Value::Null },
        "sentAt": m.date, "reason": reason,
    })
}

/// The follow-up the ledger read in a send: what you promised in it, else what you asked.
fn suggestion(promises: &[Commitment], message: &str) -> Value {
    let on: Vec<&Commitment> = promises
        .iter()
        .filter(|c| c.message_id == message)
        .collect();
    on.iter()
        .find(|c| c.direction == "owe")
        .or_else(|| on.iter().find(|c| c.direction == "waiting"))
        .map_or(
            Value::Null,
            |c| json!({"kind": c.direction, "due": c.due_at, "what": c.what}),
        )
}

fn prior(m: &Message) -> Value {
    json!({
        "unread": m.unread, "categories": m.categories,
        "flagStatus": if m.flag_status.is_empty() { "notFlagged" } else { m.flag_status.as_str() },
        "flagDue": m.flag_due,
    })
}

fn bare(id: &str) -> String {
    id.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .to_ascii_lowercase()
}

/// Reads the mailbox's sent mail, clears the follow-ups that were answered, and answers what is
/// open and what has none.
pub(super) async fn sweep(account: &str, list_inbox: bool) -> Result<Value, &'static str> {
    let me = account
        .strip_prefix("m365:")
        .unwrap_or(account)
        .to_lowercase();
    let flagged = list(account, "role:sent flagged", FLAGGED_PAGES).await?;
    let recent = list(account, "role:sent", 1).await?;
    let archived = list(account, "role:archive", 1).await?;
    // Replies wait in the Inbox: the runner has just listed it, Follow-ups lists it now.
    if list_inbox {
        super::queue::inbox(account).await?;
    }
    let copies =
        |s: &[Value]| -> Vec<Message> { s.iter().filter_map(super::history::message).collect() };
    let (flagged, recent, archived) = (copies(&flagged), copies(&recent), copies(&archived));
    let mut store = Store::open()?;
    store.put_messages(account, "sent", &flagged)?;
    store.put_messages(account, "sent", &recent)?;
    store.put_messages(account, "archive", &archived)?;

    let mut open = Vec::new();
    let mut cleared = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for m in flagged.iter().chain(&recent) {
        if !seen.insert(m.id.clone()) {
            continue;
        }
        let Some(kind) = kind_of(m) else { continue };
        let later = match m.date.as_deref() {
            Some(date) => store.later_in_thread(account, &m.thread_id, date)?,
            None => Vec::new(),
        };
        let Some(reason) = answered(kind, &me, &later) else {
            open.push(item(m, Some(kind), None));
            continue;
        };
        let change =
            json!({"categories": categories(m, None), "followUp": follow_up("notFlagged", None)});
        let reply = modify(account, std::slice::from_ref(&m.id), &change).await;
        if reply["succeededIds"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty())
        {
            let detail = json!({"prior": prior(m), "kind": kind, "reason": reason});
            store.record(
                account,
                &m.thread_id,
                "followup-cleared",
                "auto",
                &[(m.id.clone(), detail)],
            )?;
            cleared.push(item(m, Some(kind), Some(reason)));
        } else {
            open.push(item(m, Some(kind), None));
        }
    }

    // Recent sends with no follow-up: the newest of each conversation, not sent from Triage (its
    // follow-up was chosen with the send), not only to yourself, and not already decided.
    let since = (Utc::now() - Duration::days(SENT_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let replies = store.triage_replies(account)?;
    let decided = store.follow_ups_decided(account)?;
    let promises = store.commitments(account, "9999")?;
    let mut threads: HashSet<String> = HashSet::new();
    let mut unset = Vec::new();
    for m in &recent {
        if m.date.as_deref().is_none_or(|d| d < since.as_str())
            || !threads.insert(m.thread_id.clone())
        {
            continue;
        }
        let to_others =
            m.to.iter()
                .chain(&m.cc)
                .any(|a| !a.eq_ignore_ascii_case(&me));
        if kind_of(m).is_some()
            || m.flag_status == "flagged"
            || !to_others
            || decided.contains(&m.id)
            || replies.contains(&bare(&m.message_id))
        {
            continue;
        }
        let mut send = item(m, None, None);
        send["suggestion"] = suggestion(&promises, &m.id);
        unset.push(send);
    }
    Ok(json!({
        "open": open, "unset": unset, "cleared": cleared,
        "deadlines": super::queue::deadlines(),
    }))
}

pub(super) async fn follow_ups(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["accountId"])?;
    let account = account(&map)?.to_owned();
    sweep(&account, true).await
}

/// The change `kind` makes to a sent message.
pub(super) fn change(
    m: &Message,
    kind: &str,
    due: Option<&str>,
) -> Result<Option<Value>, &'static str> {
    Ok(match kind {
        "waiting" | "owe" => {
            let due = due
                .filter(|d| DateTime::parse_from_rfc3339(d).is_ok())
                .ok_or(INVALID)?;
            let name = if kind == "waiting" { "Waiting" } else { "Owe" };
            Some(
                json!({"categories": categories(m, Some(name)), "followUp": follow_up("flagged", Some(due))}),
            )
        }
        "done" => Some(
            json!({"categories": categories(m, None), "followUp": follow_up("notFlagged", None)}),
        ),
        "none" => None,
        _ => return Err(INVALID),
    })
}

pub(super) async fn set(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["accountId", "threadId", "id", "kind", "due"])?;
    let account = account(&map)?.to_owned();
    let text = |key: &str| {
        map.get(key)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or(INVALID)
    };
    let (thread, id, kind) = (text("threadId")?, text("id")?, text("kind")?);
    let due = map.get("due").and_then(Value::as_str);
    let mut store = Store::open()?;
    let m = store.message(&account, &id)?.unwrap_or_else(|| Message {
        id: id.clone(),
        thread_id: thread.clone(),
        ..Message::default()
    });
    let mut answer = json!({"succeededIds": [id], "failedIds": [], "error": null});
    if let Some(change) = change(&m, &kind, due)? {
        answer = modify(&account, std::slice::from_ref(&id), &change).await;
    }
    let done = answer["succeededIds"]
        .as_array()
        .is_some_and(|ids| !ids.is_empty());
    let decision_ids = if done {
        let detail = json!({"prior": prior(&m), "kind": kind, "due": due});
        store.record(
            &account,
            &thread,
            &format!("followup-{kind}"),
            "you",
            &[(id, detail)],
        )?
    } else {
        Vec::new()
    };
    answer["decisionIds"] = json!(decision_ids);
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(categories: &[&str], flag: &str) -> Message {
        Message {
            id: "s1".into(),
            thread_id: "t".into(),
            categories: categories.iter().map(|c| (*c).to_owned()).collect(),
            flag_status: flag.into(),
            flag_due: Some("2026-12-11T17:00:00.0000000".into()),
            ..Message::default()
        }
    }

    #[test]
    fn a_follow_up_is_its_category_on_a_flagged_send() {
        assert_eq!(kind_of(&sent(&["Waiting"], "flagged")), Some("waiting"));
        assert_eq!(kind_of(&sent(&["Client", "owe"], "flagged")), Some("owe"));
        assert_eq!(kind_of(&sent(&["Waiting"], "complete")), None);
        assert_eq!(kind_of(&sent(&[], "flagged")), None);
    }

    #[test]
    fn waiting_clears_on_any_later_message_and_owe_only_on_yours() {
        let me = "me@example.org";
        let theirs = vec![("inbox".to_owned(), "ann@x.org".to_owned())];
        let mine = vec![("sent".to_owned(), me.to_owned())];
        let my_copy = vec![("inbox".to_owned(), me.to_owned())];
        assert_eq!(answered("waiting", me, &theirs), Some("They replied"));
        assert_eq!(answered("waiting", me, &mine), Some("You wrote again"));
        assert_eq!(answered("waiting", me, &my_copy), None);
        assert_eq!(answered("owe", me, &theirs), None);
        assert_eq!(answered("owe", me, &mine), Some("You wrote again"));
        assert_eq!(answered("waiting", me, &[]), None);
    }

    #[test]
    fn setting_keeps_other_categories_and_replaces_the_follow_up() {
        let m = sent(&["Client", "Owe"], "flagged");
        let waiting = change(&m, "waiting", Some("2026-12-12T17:00:00Z"))
            .unwrap()
            .unwrap();
        assert_eq!(waiting["categories"], json!(["Client", "Waiting"]));
        assert_eq!(waiting["followUp"]["status"], "flagged");
        assert_eq!(waiting["followUp"]["due"], "2026-12-12T17:00:00+00:00");
        let done = change(&m, "done", None).unwrap().unwrap();
        assert_eq!(done["categories"], json!(["Client"]));
        assert_eq!(done["followUp"], json!({"status": "notFlagged"}));
        assert_eq!(change(&m, "none", None), Ok(None));
        assert_eq!(change(&m, "owe", None), Err(INVALID));
        assert_eq!(change(&m, "later", None), Err(INVALID));
        // A due time Graph gives without an offset is UTC.
        assert_eq!(
            item(&m, Some("owe"), None)["due"],
            "2026-12-11T17:00:00+00:00"
        );
    }
}
