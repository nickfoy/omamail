//! The Inbox queue and the decisions taken on it (docs/TRIAGE.md, "Inbox decisions").
//!
//! - `queue {accountId, order?}` lists the conversations waiting in a mailbox's Inbox: those with a
//!   message that has none of the categories that hold mail in the Inbox on purpose (`Act`, `Watch`,
//!   `Delegated`, `Travel`). `order` is `newest` (default, by the latest queued message) or `oldest`
//!   (by the earliest). Each conversation carries its queued message ids; the answer also carries the
//!   deadline choices for `act`, worked out in local time. The queued messages' header copies go to
//!   the store, which is what `decide` reads the before-state from.
//! - `decide {accountId, threadId, ids, decision, due?}` applies one decision to a conversation's
//!   queued messages: `noise` archives naked and marks read; `digest` does the same and keeps the
//!   decision, which is what the Daily Digest is built from; `know` does the same and keeps the
//!   decision until the conversation is saved to Hermes's memory; `order` (receipts, order
//!   confirmations, shipping and delivery notices) does the same for Orders & Receipts; `act` adds the `Act` category and a
//!   follow-up flag due at `due`; `watch` and `travel` add their category. Each message it applied
//!   to is recorded with what it was before. Answers `{decisionIds, succeededIds, failedIds, error}`.
//! - `undo {accountId, decisionIds}` puts those messages back as they were: in the Inbox, with their
//!   read state, categories and flag. Answers `{succeededIds, failedIds, error}`.
//!
//! Skip is not a decision: the screen moves on and nothing is recorded.
//!
//! Only Microsoft 365 accounts for now.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Duration as Days, Local, NaiveDate, TimeZone, Utc, Weekday};
use serde_json::{Value, json};

use super::history::message;
use super::store::Store;

const INVALID: &str = "invalid_params";
/// Categories that keep a conversation in the Inbox on purpose, out of the queue.
const HOLDING: [&str; 4] = ["act", "watch", "delegated", "travel"];
const PAGE: u64 = 100;
const PAGES: usize = 10;
const BUDGET: Duration = Duration::from_secs(20);
const MAX_IDS: usize = 200;
/// The hour, local time, a deadline falls at.
const DUE_HOUR: u32 = 17;

fn account(map: &serde_json::Map<String, Value>) -> Result<&str, &'static str> {
    map.get("accountId")
        .and_then(Value::as_str)
        .filter(|a| a.starts_with("m365:"))
        .ok_or(INVALID)
}

fn only(params: &Value, keys: &[&str]) -> Result<serde_json::Map<String, Value>, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(INVALID);
    }
    Ok(map.clone())
}

fn held(summary: &Value) -> bool {
    summary["categories"].as_array().is_some_and(|names| {
        names
            .iter()
            .filter_map(Value::as_str)
            .any(|name| HOLDING.contains(&name.trim().to_lowercase().as_str()))
    })
}

fn next_working_day(day: NaiveDate) -> NaiveDate {
    let mut day = day + Days::days(1);
    while matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
        day += Days::days(1);
    }
    day
}

/// The deadline days for `today`: Today, Tomorrow (the next working day), +2 (two working days on),
/// This Week (Friday of this week, or the coming Friday at a weekend) and Next Week (the Friday
/// after that).
pub(super) fn deadline_days(today: NaiveDate) -> [(&'static str, &'static str, NaiveDate); 5] {
    let tomorrow = next_working_day(today);
    let plus_two = next_working_day(tomorrow);
    let to_friday =
        (Weekday::Fri.num_days_from_monday() + 7 - today.weekday().num_days_from_monday()) % 7;
    let this_week = today + Days::days(i64::from(to_friday));
    [
        ("today", "Today", today),
        ("tomorrow", "Tomorrow", tomorrow),
        ("plus2", "+2", plus_two),
        ("thisWeek", "This Week", this_week),
        ("nextWeek", "Next Week", this_week + Days::days(7)),
    ]
}

fn deadlines() -> Vec<Value> {
    let today = Local::now().date_naive();
    deadline_days(today)
        .into_iter()
        .filter_map(|(id, label, day)| {
            let at = Local
                .from_local_datetime(&day.and_hms_opt(DUE_HOUR, 0, 0)?)
                .earliest()?;
            Some(json!({
                "id": id, "label": label, "date": day.to_string(),
                "due": at.with_timezone(&Utc).to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            }))
        })
        .collect()
}

/// Groups queued summaries (newest first, as listed) into conversations.
pub(super) fn conversations(summaries: &[Value], oldest_first: bool) -> Vec<Value> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&Value>> = HashMap::new();
    for summary in summaries.iter().filter(|s| !held(s)) {
        let Some(id) = summary["id"].as_str() else {
            continue;
        };
        let thread = summary["threadId"].as_str().unwrap_or(id).to_owned();
        if !groups.contains_key(&thread) {
            order.push(thread.clone());
        }
        groups.entry(thread).or_default().push(summary);
    }
    let date = |s: &Value| s["date"].as_str().unwrap_or_default().to_owned();
    let mut list: Vec<Value> = order
        .into_iter()
        .map(|thread| {
            let mut messages = groups.remove(&thread).unwrap_or_default();
            messages.sort_by_key(|s| std::cmp::Reverse(date(s)));
            let latest = messages[0];
            json!({
                "threadId": thread,
                "ids": messages.iter().filter_map(|s| s["id"].as_str()).collect::<Vec<_>>(),
                "latestId": latest["id"],
                "subject": latest["subject"],
                "from": latest["from"],
                "to": latest["to"],
                "cc": latest["cc"],
                "snippet": latest["snippet"],
                "date": latest["date"],
                "oldest": date(messages[messages.len() - 1]),
                "count": messages.len(),
                "unread": messages.iter().any(|s| s["unread"] == true),
                "categories": latest["categories"],
            })
        })
        .collect();
    if oldest_first {
        list.sort_by(|a, b| a["oldest"].as_str().cmp(&b["oldest"].as_str()));
    }
    list
}

pub(super) async fn queue(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["accountId", "order"])?;
    let account = account(&map)?;
    let oldest_first = match map.get("order").and_then(Value::as_str) {
        None if map.get("order").is_none_or(Value::is_null) => false,
        Some("newest") => false,
        Some("oldest") => true,
        _ => return Err(INVALID),
    };
    let started = Instant::now();
    let mut summaries: Vec<Value> = Vec::new();
    let mut token = String::new();
    let mut complete = false;
    for _ in 0..PAGES {
        let listing = crate::providers::m365::call(
            "m365.list",
            &json!({"accountId": account, "query": "role:inbox", "limit": PAGE, "pageToken": token}),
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
            complete = true;
            break;
        }
        if started.elapsed() > BUDGET {
            break;
        }
    }
    let copies: Vec<_> = summaries.iter().filter_map(message).collect();
    Store::open()?.put_messages(account, "inbox", &copies)?;
    let list = conversations(&summaries, oldest_first);
    Ok(json!({
        "total": list.len(),
        "complete": complete,
        "conversations": list,
        "deadlines": deadlines(),
    }))
}

fn ids(value: Option<&Value>) -> Result<Vec<String>, &'static str> {
    let list = value.and_then(Value::as_array).ok_or(INVALID)?;
    if list.is_empty() || list.len() > MAX_IDS {
        return Err(INVALID);
    }
    list.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or(INVALID)
        })
        .collect()
}

/// A message's flag as `m365.modify` takes it. A stored due time without an offset is in UTC (how
/// the summaries report Omamail's own flags).
pub(super) fn follow_up(status: &str, due: Option<&str>) -> Value {
    match status {
        "flagged" => {
            let due = due.and_then(|due| {
                DateTime::parse_from_rfc3339(due)
                    .or_else(|_| DateTime::parse_from_rfc3339(&format!("{due}Z")))
                    .ok()
                    .map(|d| d.with_timezone(&Utc).to_rfc3339())
            });
            json!({"status": "flagged", "due": due})
        }
        "complete" => json!({"status": "complete"}),
        _ => json!({"status": "notFlagged"}),
    }
}

fn with(categories: &[String], name: &str) -> Vec<String> {
    let mut names = categories.to_vec();
    if !names.iter().any(|c| c.eq_ignore_ascii_case(name)) {
        names.push(name.to_owned());
    }
    names
}

/// The `m365.modify` change that applies `decision` to a message whose state was `prior`.
pub(super) fn change(
    decision: &str,
    prior: &super::store::Message,
    due: Option<&str>,
) -> Result<Value, &'static str> {
    Ok(match decision {
        // Digest mail is read later in the Digest, from the Archive: it leaves the Inbox as Noise does.
        // Know mail goes to Hermes's memory from the record kept here; the mail itself is done.
        // Order mail is read in Orders & Receipts, grouped by order from the record kept here.
        "noise" | "digest" | "know" | "order" => json!({"removeLabelIds": ["INBOX", "UNREAD"]}),
        "act" => json!({
            "categories": with(&prior.categories, "Act"),
            "followUp": {"status": "flagged", "due": due.ok_or(INVALID)?},
        }),
        "watch" => json!({"categories": with(&prior.categories, "Watch")}),
        "travel" => json!({"categories": with(&prior.categories, "Travel")}),
        _ => return Err(INVALID),
    })
}

/// The `m365.modify` change that puts a message back as `detail` recorded it.
pub(super) fn restore(decision: &str, detail: &Value) -> Value {
    let prior = &detail["prior"];
    let mut change = json!({
        "categories": prior["categories"].as_array().cloned().unwrap_or_default(),
        "followUp": follow_up(
            prior["flagStatus"].as_str().unwrap_or("notFlagged"),
            prior["flagDue"].as_str(),
        ),
    });
    if matches!(decision, "noise" | "digest" | "know" | "order") {
        let mut add = vec!["INBOX"];
        if prior["unread"] == true {
            add.push("UNREAD");
        }
        change["addLabelIds"] = json!(add);
    }
    change
}

async fn modify(account: &str, ids: &[String], change: &Value) -> Value {
    let mut request = change.clone();
    request["accountId"] = json!(account);
    request["ids"] = json!(ids);
    match crate::providers::m365::call("m365.modify", &request).await {
        Ok(reply) => reply,
        Err(code) => json!({"succeededIds": [], "failedIds": ids, "error": code}),
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

pub(super) async fn decide(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["accountId", "threadId", "ids", "decision", "due"])?;
    let account = account(&map)?.to_owned();
    let thread = map
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .ok_or(INVALID)?
        .to_owned();
    let ids = ids(map.get("ids"))?;
    let decision = map.get("decision").and_then(Value::as_str).ok_or(INVALID)?;
    let due = match map.get("due") {
        None | Some(Value::Null) => None,
        Some(Value::String(due)) if DateTime::parse_from_rfc3339(due).is_ok() => Some(due.as_str()),
        Some(_) => return Err(INVALID),
    };
    if (decision == "act") != due.is_some() {
        return Err(INVALID);
    }
    let mut store = Store::open()?;
    // Messages with the same change go in one request.
    let mut batches: Vec<(Value, Vec<String>)> = Vec::new();
    let mut details: HashMap<String, Value> = HashMap::new();
    for id in &ids {
        let prior = store
            .message(&account, id)?
            .unwrap_or_else(|| super::store::Message {
                id: id.clone(),
                flag_status: "notFlagged".into(),
                ..Default::default()
            });
        let change = change(decision, &prior, due)?;
        details.insert(
            id.clone(),
            json!({
                "due": due,
                "prior": {
                    "unread": prior.unread, "categories": prior.categories,
                    "flagStatus": prior.flag_status, "flagDue": prior.flag_due,
                },
            }),
        );
        match batches.iter_mut().find(|(c, _)| *c == change) {
            Some((_, list)) => list.push(id.clone()),
            None => batches.push((change, vec![id.clone()])),
        }
    }
    let (mut succeeded, mut failed, mut error) = (Vec::new(), Vec::new(), Value::Null);
    for (change, list) in &batches {
        let reply = modify(&account, list, change).await;
        succeeded.extend(strings(&reply["succeededIds"]));
        failed.extend(strings(&reply["failedIds"]));
        if error.is_null() && !reply["error"].is_null() {
            error = reply["error"].clone();
        }
    }
    let rows: Vec<(String, Value)> = succeeded
        .iter()
        .map(|id| (id.clone(), details.remove(id).unwrap_or_default()))
        .collect();
    let decision_ids = store.record(&account, &thread, decision, &rows)?;
    Ok(json!({
        "decisionIds": decision_ids,
        "succeededIds": succeeded,
        "failedIds": failed,
        "error": error,
    }))
}

pub(super) async fn undo(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["accountId", "decisionIds"])?;
    let account = account(&map)?.to_owned();
    let wanted: Vec<i64> = map
        .get("decisionIds")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty() && list.len() <= MAX_IDS)
        .ok_or(INVALID)?
        .iter()
        .map(|v| v.as_i64().ok_or(INVALID))
        .collect::<Result<_, _>>()?;
    let store = Store::open()?;
    let rows = store.decisions(&wanted)?;
    if rows.len() != wanted.len() || rows.iter().any(|r| r.account != account) {
        return Err(INVALID);
    }
    let (mut succeeded, mut failed, mut error) = (Vec::new(), Vec::new(), Value::Null);
    let mut done = Vec::new();
    for row in rows.iter().filter(|r| !r.undone) {
        let reply = modify(
            &account,
            std::slice::from_ref(&row.message_id),
            &restore(&row.decision, &row.detail),
        )
        .await;
        if strings(&reply["succeededIds"]).contains(&row.message_id) {
            succeeded.push(row.message_id.clone());
            done.push(row.id);
        } else {
            failed.push(row.message_id.clone());
            if error.is_null() {
                error = reply["error"].clone();
            }
        }
    }
    store.set_undone(&done)?;
    Ok(json!({"succeededIds": succeeded, "failedIds": failed, "error": error}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triage::store::Message;

    fn summary(id: &str, thread: &str, date: &str, categories: &[&str]) -> Value {
        json!({
            "id": id, "threadId": thread, "date": date, "subject": format!("s-{id}"),
            "from": {"name": "Bob", "email": "bob@client.example"}, "to": [], "cc": [],
            "snippet": "", "unread": id == "b", "categories": categories,
        })
    }

    #[test]
    fn the_queue_is_conversations_without_a_holding_category_newest_or_oldest_first() {
        let rows = [
            summary("a", "t1", "2026-12-05T10:00:00.000Z", &[]),
            summary("b", "t2", "2026-12-04T10:00:00.000Z", &["Blue category"]),
            summary("c", "t1", "2026-12-01T10:00:00.000Z", &[]),
            summary("d", "t3", "2026-12-03T10:00:00.000Z", &["act"]),
            summary("e", "t4", "2026-12-02T10:00:00.000Z", &["Travel"]),
        ];
        let newest = conversations(&rows, false);
        let threads: Vec<_> = newest
            .iter()
            .map(|c| c["threadId"].as_str().unwrap())
            .collect();
        assert_eq!(threads, ["t1", "t2"]);
        assert_eq!(newest[0]["ids"], json!(["a", "c"]));
        assert_eq!(newest[0]["latestId"], "a");
        assert_eq!(newest[0]["oldest"], "2026-12-01T10:00:00.000Z");
        assert_eq!(newest[0]["count"], 2);
        assert_eq!(newest[1]["unread"], true);
        let oldest = conversations(&rows, true);
        assert_eq!(oldest[0]["threadId"], "t1");
        assert_eq!(oldest[1]["threadId"], "t2");
    }

    #[test]
    fn deadlines_skip_the_weekend_and_next_week_is_the_friday_after_this_one() {
        let day = |s: &str| s.parse::<NaiveDate>().unwrap();
        let days = |today: &str| {
            deadline_days(day(today))
                .iter()
                .map(|(_, _, d)| d.to_string())
                .collect::<Vec<_>>()
        };
        // Thursday 2026-12-03.
        assert_eq!(
            days("2026-12-03"),
            [
                "2026-12-03",
                "2026-12-04",
                "2026-12-07",
                "2026-12-04",
                "2026-12-11"
            ]
        );
        // Friday: This Week is today.
        assert_eq!(
            days("2026-12-04"),
            [
                "2026-12-04",
                "2026-12-07",
                "2026-12-08",
                "2026-12-04",
                "2026-12-11"
            ]
        );
        // Sunday: the coming Friday.
        assert_eq!(
            days("2026-12-06"),
            [
                "2026-12-06",
                "2026-12-07",
                "2026-12-08",
                "2026-12-11",
                "2026-12-18"
            ]
        );
    }

    #[test]
    fn a_decision_keeps_other_categories_and_undo_puts_back_what_was_there() {
        let prior = Message {
            unread: true,
            categories: vec!["Blue category".into()],
            flag_status: "flagged".into(),
            flag_due: Some("2026-12-11T17:00:00".into()),
            ..Message::default()
        };
        assert_eq!(
            change("act", &prior, Some("2026-12-08T17:00:00Z")).unwrap(),
            json!({"categories": ["Blue category", "Act"], "followUp": {"status": "flagged", "due": "2026-12-08T17:00:00Z"}})
        );
        assert_eq!(change("act", &prior, None), Err(INVALID));
        assert_eq!(
            change("noise", &prior, None).unwrap(),
            json!({"removeLabelIds": ["INBOX", "UNREAD"]})
        );
        assert_eq!(
            change("digest", &prior, None).unwrap(),
            json!({"removeLabelIds": ["INBOX", "UNREAD"]})
        );
        assert_eq!(change("skip", &prior, None), Err(INVALID));
        let detail = json!({"prior": {
            "unread": true, "categories": ["Blue category"],
            "flagStatus": "flagged", "flagDue": "2026-12-11T17:00:00",
        }});
        assert_eq!(
            restore("noise", &detail),
            json!({
                "categories": ["Blue category"],
                "followUp": {"status": "flagged", "due": "2026-12-11T17:00:00+00:00"},
                "addLabelIds": ["INBOX", "UNREAD"],
            })
        );
        assert_eq!(restore("digest", &detail), restore("noise", &detail));
        assert_eq!(restore("know", &detail), restore("noise", &detail));
        assert_eq!(restore("order", &detail), restore("noise", &detail));
        assert_eq!(change("order", &prior, None), change("noise", &prior, None));
        assert_eq!(change("know", &prior, None), change("noise", &prior, None));
        let plain = json!({"prior": {"unread": false, "categories": [], "flagStatus": "notFlagged", "flagDue": null}});
        assert_eq!(
            restore("watch", &plain),
            json!({"categories": [], "followUp": {"status": "notFlagged"}})
        );
    }

    #[test]
    fn decisions_are_recorded_per_message_and_undone_once() {
        let mut store = Store::open_at(&crate::triage::store::scratch("decide")).unwrap();
        let account = "m365:me@example.org";
        let ids = store
            .record(
                account,
                "t1",
                "noise",
                &[("a".into(), json!({"prior": {}})), ("b".into(), json!({}))],
            )
            .unwrap();
        assert_eq!(ids.len(), 2);
        let rows = store.decisions(&ids).unwrap();
        assert_eq!(rows[0].message_id, "a");
        assert_eq!(rows[0].detail, json!({"prior": {}}));
        assert!(!rows[1].undone);
        store.set_undone(&ids[..1]).unwrap();
        let rows = store.decisions(&ids).unwrap();
        assert!(rows[0].undone && !rows[1].undone);
    }
}
