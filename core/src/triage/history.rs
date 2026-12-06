//! `triage.history`: the history import that learning starts from (docs/TRIAGE.md, "Day one: learn
//! from history"). It pages a mailbox's Inbox, Archive, Sent Items and Deleted Items, newest first,
//! back to a cut-off date, and keeps a header copy of each message in the store. It never changes
//! the mailbox.
//!
//! - `history {accountId, months?, restart?}` works for about `BUDGET` and then answers where every
//!   folder stands: `{folders: [{folder, imported, oldest, done}], done}`. Call it again until `done`;
//!   each call carries on from the page the last one reached (the page token is in the store). The
//!   cut-off (`months`, 1 to 36, default 12) is fixed when a folder's import starts; `restart` starts
//!   every folder again with a new one. A folder the mailbox does not have is done at once.
//! - `historyStatus {}` lists every folder's import across accounts, with the messages held.
//!
//! Only Microsoft 365 accounts for now.

use std::time::{Duration, Instant};

use chrono::{DateTime, Months, Utc};
use serde_json::{Value, json};

use super::store::{Message, Progress, Store};

const FOLDERS: [&str; 4] = ["inbox", "sent", "archive", "trash"];
const BUDGET: Duration = Duration::from_secs(20);
const PAGE: u64 = 100;
const INVALID: &str = "invalid_params";

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub(super) fn emails(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|a| a["email"].as_str())
                .filter(|e| !e.is_empty())
                .map(str::to_lowercase)
                .collect()
        })
        .unwrap_or_default()
}

/// A summary (`message::content::summarize`) as the store keeps it.
pub(super) fn message(summary: &Value) -> Option<Message> {
    let id = summary["id"].as_str().filter(|id| !id.is_empty())?;
    let follow_up = &summary["followUp"];
    Some(Message {
        id: id.to_owned(),
        thread_id: summary["threadId"].as_str().unwrap_or(id).to_owned(),
        date: summary["date"].as_str().map(str::to_owned),
        from_email: summary["from"]["email"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase(),
        from_name: text(&summary["from"]["name"]),
        to: emails(&summary["to"]),
        cc: emails(&summary["cc"]),
        subject: text(&summary["subject"]),
        snippet: text(&summary["snippet"]),
        message_id: text(&summary["messageId"]),
        in_reply_to: text(&summary["inReplyTo"]),
        unread: summary["unread"] == true,
        flag_status: follow_up["status"]
            .as_str()
            .unwrap_or("notFlagged")
            .to_owned(),
        flag_due: follow_up["due"]["dateTime"].as_str().map(str::to_owned),
        categories: summary["categories"]
            .as_array()
            .map(|c| {
                c.iter()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// The messages of one page that are on or after `since`, and whether the page went past it (the
/// listing is newest first, so nothing after this page is wanted).
pub(super) fn within(summaries: &[Value], since: &DateTime<Utc>) -> (Vec<Message>, bool) {
    let mut kept = Vec::new();
    let mut past = false;
    for summary in summaries {
        let date = summary["date"]
            .as_str()
            .and_then(|d| DateTime::parse_from_rfc3339(d).ok())
            .map(|d| d.with_timezone(&Utc));
        match date {
            Some(date) if date < *since => past = true,
            _ => kept.extend(message(summary)),
        }
    }
    (kept, past)
}

fn months(value: Option<&Value>) -> Result<u32, &'static str> {
    match value {
        None | Some(Value::Null) => Ok(12),
        Some(value) => value
            .as_u64()
            .filter(|m| (1..=36).contains(m))
            .map(|m| m as u32)
            .ok_or(INVALID),
    }
}

/// One cut-off for every folder of a mailbox: the one its import started with, unless restarting.
fn cut_off(
    store: &Store,
    account: &str,
    months: u32,
    restart: bool,
) -> Result<String, &'static str> {
    if !restart {
        for folder in FOLDERS {
            if let Some(progress) = store.progress(account, folder)? {
                return Ok(progress.since);
            }
        }
    }
    Ok(Utc::now()
        .checked_sub_months(Months::new(months))
        .ok_or(INVALID)?
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

pub(super) async fn history(params: &Value) -> Result<Value, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map
        .keys()
        .any(|k| !["accountId", "months", "restart"].contains(&k.as_str()))
    {
        return Err(INVALID);
    }
    let account = map
        .get("accountId")
        .and_then(Value::as_str)
        .filter(|a| a.starts_with("m365:"))
        .ok_or(INVALID)?;
    let months = months(map.get("months"))?;
    let restart = match map.get("restart") {
        None => false,
        Some(v) => v.as_bool().ok_or(INVALID)?,
    };
    let mut store = Store::open()?;
    let since = cut_off(&store, account, months, restart)?;
    let started = Instant::now();
    for folder in FOLDERS {
        let mut progress = match store.progress(account, folder)? {
            Some(progress) if !restart => progress,
            _ => Progress {
                since: since.clone(),
                ..Progress::default()
            },
        };
        let cutoff = DateTime::parse_from_rfc3339(&progress.since)
            .map_err(|_| super::store::FAILED)?
            .with_timezone(&Utc);
        while !progress.done && started.elapsed() < BUDGET {
            let listing = crate::providers::m365::call(
                "m365.list",
                &json!({
                    "accountId": account,
                    "query": format!("role:{folder}"),
                    "limit": PAGE,
                    "pageToken": progress.next_token,
                }),
            )
            .await;
            let listing = match listing {
                Ok(listing) => listing,
                // No such folder in this mailbox (an Archive nobody made): nothing to import.
                Err("m365_folder_unavailable") => {
                    progress.done = true;
                    break;
                }
                Err(code) => {
                    store.set_progress(account, folder, &progress)?;
                    return Err(code);
                }
            };
            let now = Utc::now().timestamp_millis();
            let summaries: Vec<Value> = listing["rows"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| crate::message::content::summarize(row, now).ok())
                        .collect()
                })
                .unwrap_or_default();
            let (kept, past) = within(&summaries, &cutoff);
            store.put_messages(account, folder, &kept)?;
            progress.imported += kept.len() as i64;
            if let Some(oldest) = kept.iter().filter_map(|m| m.date.clone()).min() {
                progress.oldest = Some(oldest);
            }
            progress.next_token = text(&listing["page"]["nextPageToken"]);
            progress.done = past || progress.next_token.is_empty();
            store.set_progress(account, folder, &progress)?;
        }
        if progress.done {
            store.set_progress(account, folder, &progress)?;
        }
    }
    let mut folders = Vec::new();
    let mut all_done = true;
    for folder in FOLDERS {
        let progress = store.progress(account, folder)?.unwrap_or_default();
        all_done &= progress.done;
        folders.push(json!({
            "folder": folder, "imported": progress.imported,
            "oldest": progress.oldest, "since": progress.since, "done": progress.done,
        }));
    }
    Ok(json!({"folders": folders, "done": all_done}))
}

pub(super) fn status(params: &Value) -> Result<Value, &'static str> {
    if params.as_object().is_none_or(|map| !map.is_empty()) {
        return Err(INVALID);
    }
    let store = Store::open()?;
    let rows: Vec<Value> = store
        .history()?
        .into_iter()
        .map(|(account, folder, progress, held)| {
            json!({
                "accountId": account, "folder": folder, "since": progress.since,
                "oldest": progress.oldest, "imported": progress.imported,
                "held": held, "done": progress.done,
            })
        })
        .collect();
    Ok(json!({"version": store.version()?, "folders": rows}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, date: &str) -> Value {
        json!({
            "id": id, "threadId": "thread", "date": date,
            "from": {"name": "Bob", "email": "Bob@Client.example"},
            "to": [{"name": "", "email": "Me@Example.org"}], "cc": [],
            "subject": "Quote", "snippet": "Can you send", "messageId": "<m@x>",
            "inReplyTo": "", "unread": true, "categories": ["Act"],
            "followUp": {"status": "flagged", "due": {"dateTime": "2026-12-11T17:00:00", "timeZone": "UTC"}, "start": null},
        })
    }

    #[test]
    fn a_summary_becomes_its_header_copy_with_addresses_in_lower_case() {
        let m = message(&summary("a", "2026-11-01T10:00:00.000Z")).unwrap();
        assert_eq!(m.from_email, "bob@client.example");
        assert_eq!(m.to, vec!["me@example.org".to_owned()]);
        assert_eq!(m.flag_status, "flagged");
        assert_eq!(m.flag_due.as_deref(), Some("2026-12-11T17:00:00"));
        assert_eq!(m.categories, vec!["Act".to_owned()]);
        assert!(m.unread);
        assert!(message(&json!({"id": ""})).is_none());
    }

    #[test]
    fn a_page_is_kept_down_to_the_cut_off_and_says_when_it_went_past_it() {
        let since: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().unwrap();
        let page = [
            summary("new", "2026-11-01T10:00:00.000Z"),
            summary("undated", ""),
            summary("old", "2025-12-31T23:59:59.000Z"),
        ];
        let (kept, past) = within(&page, &since);
        let ids: Vec<_> = kept.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["new", "undated"]);
        assert!(past);
        assert!(!within(&page[..1], &since).1);
    }

    #[test]
    fn every_folder_of_a_mailbox_shares_the_cut_off_its_import_started_with() {
        let store = Store::open_at(&crate::triage::store::scratch("cutoff")).unwrap();
        let account = "m365:me@example.org";
        let fresh = cut_off(&store, account, 12, false).unwrap();
        assert!(fresh.as_str() < "9999" && fresh.ends_with('Z'));
        let started = Progress {
            since: "2025-12-06T14:06:49Z".into(),
            ..Progress::default()
        };
        store.set_progress(account, "sent", &started).unwrap();
        assert_eq!(cut_off(&store, account, 3, false).unwrap(), started.since);
        assert_ne!(cut_off(&store, account, 3, true).unwrap(), started.since);
        assert_ne!(
            cut_off(&store, "m365:other@example.org", 12, false).unwrap(),
            started.since
        );
    }

    #[test]
    fn the_window_is_one_to_thirty_six_months_and_twelve_by_default() {
        assert_eq!(months(None), Ok(12));
        assert_eq!(months(Some(&json!(36))), Ok(36));
        for bad in [json!(0), json!(37), json!("12"), json!(1.5)] {
            assert_eq!(months(Some(&bad)), Err(INVALID), "{bad}");
        }
    }
}
