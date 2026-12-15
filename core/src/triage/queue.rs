//! The Inbox queue and the decisions taken on it (docs/TRIAGE.md, "Inbox decisions").
//!
//! - `queue {accountId, order?}` lists the conversations waiting in a mailbox's Inbox: those with a
//!   message that has none of the categories that hold mail in the Inbox on purpose (`Act`, `Watch`,
//!   `Delegated`, `Travel`). `order` is `newest` (default, by the latest queued message) or `oldest`
//!   (by the earliest). Each conversation carries its queued message ids; the answer also carries the
//!   deadline choices for `act`, worked out in local time. `order` may also be `priority`. The queued messages' header copies go to
//!   the store, which is what `decide` reads the before-state from.
//! - `decide {accountId, threadId, ids, decision, due?}` applies one decision to a conversation's
//!   queued messages: `noise` archives naked and marks read; `done` (read, nothing to do: a
//!   thanks, an FYI) does the same and teaches nothing against the sender; `digest` does the same and keeps the
//!   decision, which is what the Daily Digest is built from; `know` does the same and keeps the
//!   decision until the conversation is saved to Hermes's memory, and files it under the `Know`
//!   category; `order` (receipts, order confirmations, shipping and delivery notices) and `finance`
//!   (statements and other money mail with nothing to do) do the same under `Orders` and `Finance`.
//!   Archived mail keeps only that one category: never one that says something is open, never a
//!   flag. `act` adds the `Act` category and a follow-up flag due at `due`; `bill` (a bill to pay)
//!   adds `Act` and `Finance` and the same flag; `watch` and `travel` add their category; `invite`
//!   (an invitation the app has answered with `m365.respond`) archives naked like `noise`. Each message it applied
//!   to is recorded with what it was before. Answers `{decisionIds, succeededIds, failedIds, error}`.
//! - `undo {accountId, decisionIds}` puts those messages back as they were: in the Inbox, with their
//!   read state, categories and flag. Answers `{succeededIds, failedIds, error}`.
//!
//! - Sender rules: a conversation whose newest sender (address, else `@domain`) has a filing rule
//!   (`noise`, `digest`, `finance`, `order`) is not in `conversations` but in `ruled`, with its
//!   `rule`; the app files it with `decide {…, source: "rule"}`. `rule {pattern, rule}` sets or
//!   (`rule: null`) removes a rule and answers the one it replaced; `rules {}` lists them.
//!
//! - Clients: each conversation says whether its newest sender is on the client list (`client`).
//!   `order: "priority"` (the default) puts client conversations first, the one waiting longest
//!   first, then the rest newest first. `client {sender | key, client}` adds or removes a list
//!   entry (a sender's domain, or their address at a public mail domain); `clients {}` lists them.
//!
//! - Screener: once a mailbox's past mail is imported, a conversation whose newest sender is new
//!   (never corresponded with in any mailbox, no sender rule, not a client) carries `screen: true`.
//!   Letting a sender in is the rule `screened_in`.
//!
//! - Learning: each queued conversation carries `suggestion: {decision, confidence, score, reason}`
//!   (see `learn`), or null before anything is learned. `decide` takes the `suggested` decision and
//!   its `confidence` shown when you decided, and keeps them with yours. `clientSuggestions {}`
//!   proposes client domains.
//!
//! - Answered: a conversation you replied to after its newest waiting message (a message in Sent,
//!   addressed to that sender, from Outlook, a phone, or a Triage reply whose filing did not
//!   finish) is not in `conversations` but in `answered`; the app files it with
//!   `decide {…, decision: "reply", source: "implicit"}`, which archives it and marks it read, and
//!   it shows in Auto-triaged with Undo. Once undone it stays in the queue. `queue` reads the
//!   newest page of Sent into the store first.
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

pub(super) fn account(map: &serde_json::Map<String, Value>) -> Result<&str, &'static str> {
    map.get("accountId")
        .and_then(Value::as_str)
        .filter(|a| a.starts_with("m365:"))
        .ok_or(INVALID)
}

pub(super) fn only(
    params: &Value,
    keys: &[&str],
) -> Result<serde_json::Map<String, Value>, &'static str> {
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

/// When something due on `day` is due: the end of that working day, local time, as RFC 3339.
pub(super) fn due_on(day: NaiveDate) -> Option<String> {
    let at = Local
        .from_local_datetime(&day.and_hms_opt(DUE_HOUR, 0, 0)?)
        .earliest()?;
    Some(
        at.with_timezone(&Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    )
}

pub(super) fn deadlines() -> Vec<Value> {
    let today = Local::now().date_naive();
    deadline_days(today)
        .into_iter()
        .filter_map(|(id, label, day)| {
            Some(json!({
                "id": id, "label": label, "date": day.to_string(), "due": due_on(day)?,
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
                "dates": messages.iter().rev().map(|s| date(s)).collect::<Vec<_>>(),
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
    let (oldest_first, priority) = match map.get("order").and_then(Value::as_str) {
        None if map.get("order").is_none_or(Value::is_null) => (false, true),
        Some("priority") => (false, true),
        Some("newest") => (false, false),
        Some("oldest") => (true, false),
        _ => return Err(INVALID),
    };
    let (listed, _) = tokio::join!(inbox(account), recent_sent(account));
    let (summaries, complete) = listed?;
    // OpenAI reads what it has not yet, behind the answer; `rebands` brings its verdicts in.
    let unread = conversations(&summaries, false);
    let owner = account.to_owned();
    tokio::spawn(async move { super::classify::ensure(&owner, &unread).await });
    build(account, &summaries, complete, oldest_first, priority)
}

/// The last Inbox listing of each mailbox, for `rebands`.
static LISTED: std::sync::LazyLock<std::sync::Mutex<HashMap<String, (Vec<Value>, bool)>>> =
    std::sync::LazyLock::new(Default::default);

/// `rebands {accountId}`: each conversation of the last listing's suggestion and band again, now
/// that OpenAI may have read more of them, without listing the Inbox again.
pub(super) fn rebands(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["accountId"])?;
    let account = account(&map)?;
    let Some((summaries, complete)) = LISTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(account)
        .cloned()
    else {
        return Ok(json!({"conversations": [], "reading": 0, "classifierError": null}));
    };
    let answer = build(account, &summaries, complete, false, false)?;
    let list: Vec<Value> = answer["conversations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            json!({
                "threadId": c["threadId"], "suggestion": c["suggestion"],
                "learned": c["learned"], "band": c["band"], "reading": c["reading"],
            })
        })
        .collect();
    Ok(json!({
        "conversations": list,
        "reading": answer["reading"],
        "classifierError": answer["classifierError"],
    }))
}

/// Every message in a mailbox's Inbox, newest first, as far as one listing goes; their header
/// copies go to the store.
pub(super) async fn inbox(account: &str) -> Result<(Vec<Value>, bool), &'static str> {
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
    LISTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(account.to_owned(), (summaries.clone(), complete));
    Ok((summaries, complete))
}

/// The newest page of Sent, into the store, so a reply sent anywhere (Outlook, a phone, or Triage
/// whose filing did not finish) is known when the queue is built. Best effort: without it the
/// store's older copy of Sent is used.
async fn recent_sent(account: &str) {
    let Ok(sent) = super::followups::list(account, "role:sent", 1).await else {
        return;
    };
    let copies: Vec<_> = sent.iter().filter_map(message).collect();
    if let Ok(mut store) = Store::open() {
        let _ = store.put_messages(account, "sent", &copies);
    }
}

/// Whether you answered a conversation after its newest waiting message: a message in Sent
/// dated later and addressed to that message's sender. A forward to someone else is not an
/// answer.
pub(super) fn answered(sent: &[(String, Vec<String>)], latest: &str, sender: &str) -> bool {
    let sender = sender.trim().to_lowercase();
    let Ok(latest) = DateTime::parse_from_rfc3339(latest) else {
        return false;
    };
    !sender.is_empty()
        && sent.iter().any(|(date, to)| {
            DateTime::parse_from_rfc3339(date).is_ok_and(|d| d > latest)
                && to.iter().any(|t| *t == sender)
        })
}

/// Conversations of the Inbox whose messages hold one of `categories` on purpose.
fn holding(summaries: &[Value], category: &str) -> std::collections::HashSet<String> {
    summaries
        .iter()
        .filter(|s| {
            s["categories"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| c.as_str().is_some_and(|c| c.eq_ignore_ascii_case(category)))
        })
        .filter_map(|s| s["threadId"].as_str().or(s["id"].as_str()))
        .map(str::to_owned)
        .collect()
}

/// The queue answer for an Inbox listing.
pub(super) fn build(
    account: &str,
    summaries: &[Value],
    complete: bool,
    oldest_first: bool,
    priority: bool,
) -> Result<Value, &'static str> {
    let store = Store::open()?;
    let bands = super::auto::Bands::read(&store)?;
    let watched = holding(summaries, "watch");
    let trips = holding(summaries, "travel");
    let rules = store.rules()?;
    let clients = store.clients()?;
    // Learning is a help, never a reason the queue cannot be read.
    let learned = super::learn::learned(&store, &clients).ok();
    // Until the mailbox's past mail is read, nobody can be told apart as new.
    let known = if store.history_done(account)? {
        Some(store.known_senders()?)
    } else {
        None
    };
    // Verdicts saved before a restart are read in before anyone is told they are being read.
    super::classify::recall(&store, account);
    let reading_on = super::classify::configured();
    let written_to = store.written_to()?;
    let (mut list, ruled): (Vec<Value>, Vec<Value>) = conversations(summaries, oldest_first)
        .into_iter()
        .map(|mut c| {
            let sender = c["from"]["email"].as_str().unwrap_or_default().to_owned();
            let thread = c["threadId"].as_str().unwrap_or_default().to_owned();
            // New mail in a conversation you watch, or in a trip's, comes back to you.
            c["watched"] = json!(watched.contains(&thread));
            c["trip"] = json!(trips.contains(&thread));
            c["kind"] = json!(super::kinds::kind_hint(
                c["subject"].as_str().unwrap_or_default()
            ));
            c["exception"] = json!(super::kinds::exception(
                c["subject"].as_str().unwrap_or_default(),
                c["snippet"].as_str().unwrap_or_default(),
            ));
            if let Some(rule) = rule_for(&rules, &sender).filter(|r| FILING.contains(r)) {
                c["rule"] = json!(rule);
            }
            // Answered since it came, and not taken back after the app filed it so before.
            let ids: Vec<String> = c["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| i.as_str().map(str::to_owned))
                .collect();
            if store
                .sent_in_thread(account, &thread)
                .is_ok_and(|sent| answered(&sent, c["date"].as_str().unwrap_or_default(), &sender))
                && store.implicit_undone(account, &ids) == Ok(false)
            {
                c["answered"] = json!(true);
            }
            let client = client_of(&clients, &sender).is_some();
            c["client"] = json!(client);
            if client {
                let thread = c["threadId"].as_str().unwrap_or_default().to_owned();
                let answered = store.last_sent(account, &thread).ok().flatten();
                c["clock"] = clock(&c["dates"], answered.as_deref(), Local::now().naive_local());
            }
            c["correspondent"] = json!(written_to.contains(&sender.to_lowercase()));
            if let Some(learned) = &learned {
                let to = super::history::emails(&c["to"]);
                let cc = super::history::emails(&c["cc"]);
                let subject = c["subject"].as_str().unwrap_or_default().to_owned();
                c["suggestion"] = learned
                    .suggest(account, &sender, &to, &cc, &subject, client)
                    .unwrap_or(Value::Null);
            }
            // OpenAI's reading of the text, when there is one, is the suggestion; learning's
            // stays beside it as `learned`.
            let latest = c["latestId"].as_str().unwrap_or_default().to_owned();
            if let Some(read) = super::classify::of(account, &latest) {
                c["learned"] = c["suggestion"].take();
                c["suggestion"] = json!({
                    "decision": read.decision,
                    "confidence": read.probability,
                    "score": 0,
                    "reason": "",
                    "by": "openai",
                });
            } else if reading_on {
                c["reading"] = json!(true);
            }
            c["screen"] = json!(
                !client
                    && known
                        .as_ref()
                        .is_some_and(|known| new_sender(known, &rules, account, &sender))
            );
            let never = rule_for(&rules, &sender) == Some("never_automate");
            c["band"] = json!(bands.band(&c, never));
            c
        })
        .partition(|c| c["rule"].is_null() && c["answered"].is_null());
    // A conversation you answered is filed as a reply, ahead of any sender rule.
    let (answered, ruled): (Vec<Value>, Vec<Value>) =
        ruled.into_iter().partition(|c| c["answered"] == true);
    if priority {
        prioritize(&mut list);
    }
    let reading = list.iter().filter(|c| c["reading"] == true).count();
    Ok(json!({
        "total": list.len(),
        "reading": reading,
        "classifierError": super::classify::error(),
        "complete": complete,
        "conversations": list,
        "ruled": ruled,
        "answered": answered,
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
        // An answered invitation is done: the answer is in the calendar, sent by the app first.
        // Done: read, nothing to do (a thanks, an FYI). Archived like Noise, but it says nothing
        // against the sender, so learning keeps them apart.
        // Reply: a conversation you answered outside the app's Reply, filed for you.
        "noise" | "digest" | "invite" | "done" | "reply" => {
            json!({"removeLabelIds": ["INBOX", "UNREAD"]})
        }
        // Filed: archived with the one category that says what kind of mail it is, so it can be
        // found by it in Outlook. Know mail also goes to Hermes's memory from the record kept here.
        "finance" | "order" | "know" | "trip" => json!({
            "removeLabelIds": ["INBOX", "UNREAD"],
            "categories": [kind(decision)],
        }),
        // Mail that stays in the Inbox is read too: you have triaged it, and its flag or category
        // is what keeps it in view.
        "act" => json!({
            "removeLabelIds": ["UNREAD"],
            "categories": with(&prior.categories, "Act"),
            "followUp": {"status": "flagged", "due": due.ok_or(INVALID)?},
        }),
        // A bill to pay: chased as Act until it is paid, and filed as Finance already.
        "bill" => json!({
            "removeLabelIds": ["UNREAD"],
            "categories": with(&with(&prior.categories, "Act"), "Finance"),
            "followUp": {"status": "flagged", "due": due.ok_or(INVALID)?},
        }),
        "watch" => {
            json!({"removeLabelIds": ["UNREAD"], "categories": with(&prior.categories, "Watch")})
        }
        "travel" => {
            json!({"removeLabelIds": ["UNREAD"], "categories": with(&prior.categories, "Travel")})
        }
        _ => return Err(INVALID),
    })
}

/// The category a filed decision leaves on archived mail.
pub(super) fn kind(decision: &str) -> &'static str {
    match decision {
        "finance" => "Finance",
        "order" => "Orders",
        "trip" => "Travel",
        _ => "Know",
    }
}

/// The decisions that take a conversation out of the Inbox.
pub(super) fn archives(decision: &str) -> bool {
    matches!(
        decision,
        "noise" | "digest" | "know" | "order" | "finance" | "reply" | "invite" | "trip" | "done"
    )
}

/// The decisions that mark mail read: every one you make in Triage.
pub(super) fn marks_read(decision: &str) -> bool {
    archives(decision) || matches!(decision, "act" | "bill" | "watch" | "travel")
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
    let mut add = Vec::new();
    if archives(decision) {
        add.push("INBOX");
    }
    if marks_read(decision) && prior["unread"] == true {
        add.push("UNREAD");
    }
    if !add.is_empty() {
        change["addLabelIds"] = json!(add);
    }
    change
}

pub(super) async fn modify(account: &str, ids: &[String], change: &Value) -> Value {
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
    let map = only(
        params,
        &[
            "accountId",
            "threadId",
            "ids",
            "decision",
            "due",
            "source",
            "suggested",
            "confidence",
        ],
    )?;
    // What was suggested when you decided, kept beside your decision to measure suggestions by.
    let suggested = match map.get("suggested") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if super::learn::LABELS.contains(&s.as_str()) => Some(s.as_str()),
        Some(_) => return Err(INVALID),
    };
    let confidence = match map.get("confidence") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(
            n.as_f64()
                .filter(|c| (0.0..=1.0).contains(c))
                .ok_or(INVALID)?,
        ),
        Some(_) => return Err(INVALID),
    };
    // `rule`: the decision a sender rule made, which the app applies for you.
    let source = match map.get("source").and_then(Value::as_str) {
        None if map.get("source").is_none_or(Value::is_null) => "you",
        Some("you") => "you",
        Some("rule") => "rule",
        // The runner, filing a conversation above an automatic threshold you turned on.
        Some("auto") => "auto",
        // The app, filing a conversation you already answered (`answered` in the queue).
        Some("implicit") => "implicit",
        _ => return Err(INVALID),
    };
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
    // Only a reply the app saw in Sent is filed as one; a reply sent from Triage is `replied`.
    if (decision == "reply") != (source == "implicit") {
        return Err(INVALID);
    }
    if matches!(decision, "act" | "bill") != due.is_some() {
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
        if gone_with_answer(decision, &reply) {
            // Outlook moves a meeting request out of the Inbox itself once it is answered (to
            // Deleted Items, by default): it has left the Inbox, which is all filing it does.
            succeeded.extend(strings(&reply["failedIds"]));
            continue;
        }
        failed.extend(strings(&reply["failedIds"]));
        if error.is_null() && !reply["error"].is_null() {
            error = reply["error"].clone();
        }
    }
    let rows: Vec<(String, Value)> = succeeded
        .iter()
        .map(|id| (id.clone(), details.remove(id).unwrap_or_default()))
        .collect();
    let decision_ids = store.record(&account, &thread, decision, source, &rows)?;
    store.suggested(&decision_ids, suggested, confidence)?;
    // What the Digest, Orders & Receipts and trips keep is read after the answer: the mail is
    // already where it belongs.
    if matches!(decision, "digest" | "order" | "travel") && !succeeded.is_empty() {
        tokio::spawn(super::kinds::capture(
            account.clone(),
            thread.clone(),
            decision.to_owned(),
            succeeded.clone(),
        ));
    }
    Ok(json!({
        "decisionIds": decision_ids,
        "succeededIds": succeeded,
        "failedIds": failed,
        "error": error,
    }))
}

/// An answered invitation whose request Outlook has already taken out of the Inbox.
fn gone_with_answer(decision: &str, reply: &Value) -> bool {
    decision == "invite" && reply["error"] == "m365_message_not_found"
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

/// The categories a sent message's follow-up puts on it.
pub(super) fn follow_up_change(kind: &str, due: &str) -> Result<Value, &'static str> {
    let category = match kind {
        "waiting" => "Waiting",
        "owe" => "Owe",
        _ => return Err(INVALID),
    };
    DateTime::parse_from_rfc3339(due).map_err(|_| INVALID)?;
    Ok(json!({"categories": [category], "followUp": {"status": "flagged", "due": due}}))
}

fn bare_id(id: &str) -> String {
    id.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .to_ascii_lowercase()
}

/// The copy in Sent of the reply that carries `message_id`; failing that (a server that
/// rewrote the Message-ID), the newest message of the conversation sent since `since`.
pub(super) fn sent_copy(
    summaries: &[Value],
    message_id: &str,
    thread: &str,
    since: &str,
) -> Option<String> {
    let wanted = bare_id(message_id);
    let by_id = summaries.iter().find(|s| {
        s["messageId"]
            .as_str()
            .is_some_and(|m| bare_id(m) == wanted)
    });
    let found = by_id.or_else(|| {
        summaries.iter().find(|s| {
            s["threadId"].as_str() == Some(thread) && s["date"].as_str().is_some_and(|d| d >= since)
        })
    })?;
    found["id"].as_str().map(str::to_owned)
}

/// `replied {accountId, threadId, ids, messageId, sentAt, followUp?}`: the reply to a conversation
/// has been sent (the outbox said so). The conversation's queued messages are archived naked and
/// marked read, and recorded as `reply`; the reply's copy in Sent is found (Exchange files it a
/// moment after sending, so this looks a few times) and given its follow-up,
/// `{kind: "waiting" | "owe", due}`. Answers
/// `{succeededIds, failedIds, decisionIds, sentId, followUp: "set" | "none" | "notFound" | "failed", error}`.
pub(super) async fn replied(params: &Value) -> Result<Value, &'static str> {
    let map = only(
        params,
        &[
            "accountId",
            "threadId",
            "ids",
            "messageId",
            "sentAt",
            "followUp",
        ],
    )?;
    let account = account(&map)?.to_owned();
    let thread = map
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .ok_or(INVALID)?
        .to_owned();
    let ids = ids(map.get("ids"))?;
    let message_id = map
        .get("messageId")
        .and_then(Value::as_str)
        .filter(|m| !m.trim().is_empty())
        .ok_or(INVALID)?
        .to_owned();
    let sent_at = map
        .get("sentAt")
        .and_then(Value::as_str)
        .filter(|d| DateTime::parse_from_rfc3339(d).is_ok())
        .ok_or(INVALID)?
        .to_owned();
    let follow = match map.get("followUp") {
        None | Some(Value::Null) => None,
        Some(f) => Some(follow_up_change(
            f["kind"].as_str().ok_or(INVALID)?,
            f["due"].as_str().ok_or(INVALID)?,
        )?),
    };
    let mut store = Store::open()?;
    let mut rows = Vec::new();
    for id in &ids {
        let prior = store.message(&account, id)?.unwrap_or_default();
        rows.push((
            id.clone(),
            json!({
                "messageId": message_id, "followUp": map.get("followUp"),
                "prior": {
                    "unread": prior.unread, "categories": prior.categories,
                    "flagStatus": if prior.flag_status.is_empty() { "notFlagged".into() } else { prior.flag_status },
                    "flagDue": prior.flag_due,
                },
            }),
        ));
    }
    let reply = modify(
        &account,
        &ids,
        &json!({"removeLabelIds": ["INBOX", "UNREAD"]}),
    )
    .await;
    let succeeded = strings(&reply["succeededIds"]);
    let kept: Vec<(String, Value)> = rows
        .into_iter()
        .filter(|(id, _)| succeeded.contains(id))
        .collect();
    let decision_ids = store.record(&account, &thread, "reply", "you", &kept)?;
    let mut answer = json!({
        "succeededIds": succeeded, "failedIds": reply["failedIds"], "decisionIds": decision_ids,
        "sentId": null, "followUp": "none", "error": reply["error"],
    });
    let Some(change) = follow else {
        return Ok(answer);
    };
    // The window a sent copy is looked for in: a minute before the outbox said it went.
    let since = DateTime::parse_from_rfc3339(&sent_at)
        .map(|d| {
            (d.with_timezone(&Utc) - Days::minutes(1))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        })
        .map_err(|_| INVALID)?;
    let mut sent_id = None;
    for attempt in 0..6 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
        let Ok(listing) = crate::providers::m365::call(
            "m365.list",
            &json!({"accountId": account, "query": "role:sent", "limit": 25}),
        )
        .await
        else {
            continue;
        };
        let now = Utc::now().timestamp_millis();
        let summaries: Vec<Value> = listing["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| crate::message::content::summarize(row, now).ok())
            .collect();
        sent_id = sent_copy(&summaries, &message_id, &thread, &since);
        if sent_id.is_some() {
            break;
        }
    }
    let Some(sent_id) = sent_id else {
        answer["followUp"] = json!("notFound");
        return Ok(answer);
    };
    let marked = modify(&account, std::slice::from_ref(&sent_id), &change).await;
    answer["sentId"] = json!(sent_id);
    answer["followUp"] = if strings(&marked["succeededIds"]).contains(&sent_id) {
        json!("set")
    } else {
        json!("failed")
    };
    Ok(answer)
}

/// The sender rules that file a conversation without you, as decisions of the same name.
const FILING: [&str; 4] = ["noise", "digest", "finance", "order"];
/// Every rule a sender can be given.
const RULES: [&str; 8] = [
    "noise",
    "digest",
    "finance",
    "order",
    "act",
    "never_automate",
    "screened_in",
    "screened_out",
];

/// A rule's pattern: a whole address, or `@domain` for everyone at a domain, in lower case.
fn pattern(value: &str) -> Option<String> {
    let value = value.trim().to_lowercase();
    let (local, domain) = value.split_once('@')?;
    let fine = |part: &str| {
        !part.is_empty()
            && !part.contains('@')
            && !part.chars().any(|c| c.is_whitespace() || c.is_control())
    };
    (fine(domain)
        && domain.contains('.')
        && (local.is_empty() || fine(local))
        && value.len() <= 254)
        .then_some(value)
}

/// The rule for a sender: their address's own, else their domain's.
pub(super) fn rule_for<'a>(rules: &'a [(String, String)], sender: &str) -> Option<&'a str> {
    let sender = sender.trim().to_lowercase();
    let domain = sender.rsplit_once('@').map(|(_, d)| format!("@{d}"))?;
    let find = |key: &str| {
        rules
            .iter()
            .find(|(p, _)| p == key)
            .map(|(_, r)| r.as_str())
    };
    find(&sender).or_else(|| find(&domain))
}

/// Mail domains anyone can have an address at: a client there is one address, not the domain.
pub(super) const PUBLIC_DOMAINS: [&str; 22] = [
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "hotmail.com",
    "hotmail.co.uk",
    "live.com",
    "msn.com",
    "yahoo.com",
    "yahoo.co.uk",
    "ymail.com",
    "icloud.com",
    "me.com",
    "mac.com",
    "aol.com",
    "proton.me",
    "protonmail.com",
    "pm.me",
    "gmx.com",
    "gmx.net",
    "mail.com",
    "zoho.com",
    "fastmail.com",
];

/// What the client list keeps for a sender: their domain, or their address at a public domain.
pub(super) fn client_key(sender: &str) -> Option<String> {
    let sender = pattern(sender).filter(|p| !p.starts_with('@'))?;
    let (_, domain) = sender.rsplit_once('@')?;
    Some(if PUBLIC_DOMAINS.contains(&domain) {
        sender.clone()
    } else {
        domain.to_owned()
    })
}

/// The client list entry a sender is on: their address, else their domain.
pub(super) fn client_of<'a>(clients: &'a [(String, String)], sender: &str) -> Option<&'a str> {
    let sender = sender.trim().to_lowercase();
    let (_, domain) = sender.rsplit_once('@')?;
    clients
        .iter()
        .find(|(key, _)| *key == sender || key == domain)
        .map(|(key, _)| key.as_str())
}

/// A sender to screen: never corresponded with, no rule of any kind, and not this mailbox.
pub(super) fn new_sender(
    known: &std::collections::HashSet<String>,
    rules: &[(String, String)],
    account: &str,
    sender: &str,
) -> bool {
    let sender = sender.trim().to_lowercase();
    let own = account
        .strip_prefix("m365:")
        .unwrap_or(account)
        .to_lowercase();
    !sender.is_empty()
        && sender != own
        && !known.contains(&sender)
        && rule_for(rules, &sender).is_none()
}

/// A client's response target: one working day.
pub(super) const CLIENT_TARGET_HOURS: f64 = 8.0;
/// The working day, local time, Monday to Friday.
const WORK_START: u32 = 9;
const WORK_END: u32 = 17;

/// Working hours (Monday to Friday, 09:00 to 17:00) between two local times.
pub(super) fn working_hours(from: chrono::NaiveDateTime, to: chrono::NaiveDateTime) -> f64 {
    if to <= from {
        return 0.0;
    }
    let mut total = 0.0;
    let mut day = from.date();
    while day <= to.date() {
        if !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            let start = day
                .and_hms_opt(WORK_START, 0, 0)
                .unwrap_or_default()
                .max(from);
            let end = day.and_hms_opt(WORK_END, 0, 0).unwrap_or_default().min(to);
            if end > start {
                total += (end - start).num_seconds() as f64 / 3600.0;
            }
        }
        day = day.succ_opt().unwrap_or(day);
        if day == NaiveDate::MAX {
            break;
        }
    }
    total
}

/// A client conversation's clock: since the oldest message in the Inbox you have not answered
/// (sent after it), in working hours, and whether that is past the target. `dates` are the
/// conversation's Inbox messages, oldest first (RFC 3339, UTC); `answered` your last send on it.
pub(super) fn clock(dates: &Value, answered: Option<&str>, now: chrono::NaiveDateTime) -> Value {
    let since = dates
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|d| answered.is_none_or(|sent| *d > sent));
    let Some(since) = since else {
        return Value::Null;
    };
    let Ok(at) = DateTime::parse_from_rfc3339(since) else {
        return Value::Null;
    };
    let hours = working_hours(at.with_timezone(&Local).naive_local(), now);
    json!({
        "since": since,
        "hours": (hours * 10.0).round() / 10.0,
        "over": hours >= CLIENT_TARGET_HOURS,
    })
}

/// Priority order: client conversations first, the one waiting longest first; then the rest,
/// newest first, as they came.
pub(super) fn prioritize(list: &mut [Value]) {
    list.sort_by(|a, b| {
        let client = |c: &Value| c["client"] == true;
        let waiting = |c: &Value| {
            c["clock"]["since"]
                .as_str()
                .or(c["oldest"].as_str())
                .map(str::to_owned)
        };
        match (client(a), client(b)) {
            (true, true) => waiting(a).cmp(&waiting(b)),
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (false, false) => std::cmp::Ordering::Equal,
        }
    });
}

/// `client {sender | key, client}` puts a sender's domain (or their address at a public mail
/// domain) on the client list, or a list entry `key` itself, or takes it off with `client:
/// false`. Answers `{key, client, prior}`.
pub(super) fn client(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["sender", "key", "client"])?;
    let key = match (
        map.get("sender").and_then(Value::as_str),
        map.get("key").and_then(Value::as_str),
    ) {
        (Some(sender), None) => client_key(sender),
        (None, Some(key)) => {
            let key = key.trim().to_lowercase();
            let fine = if key.contains('@') {
                pattern(&key).is_some_and(|p| !p.starts_with('@'))
            } else {
                pattern(&format!("@{key}")).is_some()
            };
            fine.then_some(key)
        }
        _ => None,
    }
    .ok_or(INVALID)?;
    let client = map.get("client").and_then(Value::as_bool).ok_or(INVALID)?;
    let prior = Store::open()?.set_client(&key, client)?;
    Ok(json!({"key": key, "client": client, "prior": prior}))
}

/// `clientSuggestions {}`: domains history says may be clients,
/// `{suggestions: [{key, replied, threads}]}`, most replied to first.
pub(super) fn client_suggestions(params: &Value) -> Result<Value, &'static str> {
    only(params, &[])?;
    let store = Store::open()?;
    let found =
        super::learn::client_suggestions(&store.examples()?, &store.clients()?, &PUBLIC_DOMAINS);
    Ok(json!({"suggestions": found}))
}

/// `clients {}`: the client list, `{clients: [{key, name}]}`.
pub(super) fn clients(params: &Value) -> Result<Value, &'static str> {
    only(params, &[])?;
    let clients: Vec<Value> = Store::open()?
        .clients()?
        .into_iter()
        .map(|(key, name)| json!({"key": key, "name": name}))
        .collect();
    Ok(json!({"clients": clients}))
}

/// `rule {pattern, rule}` sets the rule for an address or `@domain` (`rule: null` removes it);
/// answers `{pattern, rule, prior}`, `prior` being the rule it replaced.
pub(super) fn rule(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["pattern", "rule"])?;
    let pattern = map
        .get("pattern")
        .and_then(Value::as_str)
        .and_then(pattern)
        .ok_or(INVALID)?;
    let rule = match map.get("rule") {
        None | Some(Value::Null) => None,
        Some(Value::String(rule)) if RULES.contains(&rule.as_str()) => Some(rule.as_str()),
        Some(_) => return Err(INVALID),
    };
    let prior = Store::open()?.set_rule(&pattern, rule)?;
    Ok(json!({"pattern": pattern, "rule": rule, "prior": prior}))
}

/// `rules {}`: every sender rule, `{rules: [{pattern, rule}]}`.
pub(super) fn rules(params: &Value) -> Result<Value, &'static str> {
    only(params, &[])?;
    let rules: Vec<Value> = Store::open()?
        .rules()?
        .into_iter()
        .map(|(pattern, rule)| json!({"pattern": pattern, "rule": rule}))
        .collect();
    Ok(json!({"rules": rules}))
}

/// `conversation {accountId, threadId}`: the messages of a conversation the store holds (the
/// history import and the queue keep them), oldest first: `{messages: [{id, folder, date, from,
/// to, subject, snippet, unread}]}`. Mail newer than the last import shows only once it is queued.
pub(super) fn conversation(params: &Value) -> Result<Value, &'static str> {
    let map = only(params, &["accountId", "threadId"])?;
    let account = account(&map)?;
    let thread = map
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .ok_or(INVALID)?;
    let messages: Vec<Value> = Store::open()?
        .thread(account, thread)?
        .into_iter()
        .map(|(folder, m)| {
            json!({
                "id": m.id, "folder": folder, "date": m.date,
                "from": {"name": m.from_name, "email": m.from_email},
                "to": m.to, "subject": m.subject, "snippet": m.snippet, "unread": m.unread,
            })
        })
        .collect();
    Ok(json!({"messages": messages}))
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
    fn a_conversation_is_answered_by_a_later_send_to_its_sender_not_by_a_forward_or_an_older_one() {
        let latest = "2026-12-14T23:37:27.000Z";
        let sent =
            |date: &str, to: &[&str]| (date.to_owned(), to.iter().map(|t| t.to_string()).collect());
        // You replied to her after her message: answered, whatever case her address came in.
        assert!(answered(
            &[sent("2026-12-15T00:21:18.000Z", &["deb@gldn.example"])],
            latest,
            "Deb@GLDN.example"
        ));
        // Your earlier reply, before her newest message, does not answer it.
        assert!(!answered(
            &[sent("2026-12-14T20:00:00.000Z", &["deb@gldn.example"])],
            latest,
            "deb@gldn.example"
        ));
        // A forward to a colleague is not an answer to her.
        assert!(!answered(
            &[sent("2026-12-15T00:21:18.000Z", &["sam@example.org"])],
            latest,
            "deb@gldn.example"
        ));
        // Nothing sent, an unknown sender, or an unreadable date: still waiting.
        assert!(!answered(&[], latest, "deb@gldn.example"));
        assert!(!answered(
            &[sent("2026-12-15T00:21:18.000Z", &[""])],
            latest,
            ""
        ));
        assert!(!answered(
            &[sent("yesterday", &["deb@gldn.example"])],
            latest,
            "deb@gldn.example"
        ));
        assert!(!answered(
            &[sent("2026-12-15T00:21:18.000Z", &["deb@gldn.example"])],
            "",
            "deb@gldn.example"
        ));
    }

    #[test]
    fn a_reply_the_app_files_archives_it_and_marks_it_read() {
        let prior = Message::default();
        assert_eq!(
            change("reply", &prior, None).unwrap(),
            json!({"removeLabelIds": ["INBOX", "UNREAD"]})
        );
        let back = restore(
            "reply",
            &json!({"prior": {"categories": [], "flagStatus": "flagged", "unread": true}}),
        );
        assert_eq!(back["addLabelIds"], json!(["INBOX", "UNREAD"]));
        assert_eq!(back["followUp"]["status"], "flagged");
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
    fn an_answered_invitation_outlook_already_moved_counts_as_filed() {
        let gone =
            json!({"succeededIds": [], "failedIds": ["m1"], "error": "m365_message_not_found"});
        assert!(gone_with_answer("invite", &gone));
        assert!(!gone_with_answer("done", &gone));
        let refused = json!({"succeededIds": [], "failedIds": ["m1"], "error": "m365_timeout"});
        assert!(!gone_with_answer("invite", &refused));
    }

    #[test]
    fn done_archives_and_marks_read_like_noise_and_undo_brings_it_back() {
        let prior = crate::triage::store::Message {
            unread: true,
            flag_status: "notFlagged".into(),
            ..Default::default()
        };
        assert_eq!(
            change("done", &prior, None).unwrap(),
            json!({"removeLabelIds": ["INBOX", "UNREAD"]})
        );
        assert!(archives("done"));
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
            json!({"removeLabelIds": ["UNREAD"], "categories": ["Blue category", "Act"], "followUp": {"status": "flagged", "due": "2026-12-08T17:00:00Z"}})
        );
        // Mail that stays in the Inbox is marked read, and Undo makes it unread again.
        for kept in ["watch", "travel"] {
            assert_eq!(
                change(kept, &prior, None).unwrap()["removeLabelIds"],
                json!(["UNREAD"])
            );
        }
        let detail_kept =
            json!({"prior": {"unread": true, "categories": [], "flagStatus": "notFlagged"}});
        assert_eq!(
            restore("act", &detail_kept)["addLabelIds"],
            json!(["UNREAD"])
        );
        let was_read =
            json!({"prior": {"unread": false, "categories": [], "flagStatus": "notFlagged"}});
        assert!(restore("watch", &was_read).get("addLabelIds").is_none());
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
        assert_eq!(
            change("invite", &prior, None),
            change("noise", &prior, None)
        );
        for filed in ["know", "order", "finance", "digest", "reply", "invite"] {
            assert_eq!(
                restore(filed, &detail),
                restore("noise", &detail),
                "{filed}"
            );
        }
        // Filed mail keeps the one category of its kind, and nothing it had before.
        assert_eq!(
            change("finance", &prior, None).unwrap(),
            json!({"removeLabelIds": ["INBOX", "UNREAD"], "categories": ["Finance"]})
        );
        assert_eq!(
            change("order", &prior, None).unwrap()["categories"],
            json!(["Orders"])
        );
        assert_eq!(
            change("know", &prior, None).unwrap()["categories"],
            json!(["Know"])
        );
        assert_eq!(
            change("digest", &prior, None),
            change("noise", &prior, None)
        );
        // A bill is chased and filed at once.
        assert_eq!(
            change("bill", &prior, Some("2026-12-11T17:00:00Z")).unwrap(),
            json!({"removeLabelIds": ["UNREAD"], "categories": ["Blue category", "Act", "Finance"], "followUp": {"status": "flagged", "due": "2026-12-11T17:00:00Z"}})
        );
        assert_eq!(change("bill", &prior, None), Err(INVALID));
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
                "you",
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

    #[test]
    fn a_reply_is_found_in_sent_by_its_message_id_or_else_by_its_conversation() {
        let row = |id: &str, mid: &str, thread: &str, date: &str| json!({"id": id, "messageId": mid, "threadId": thread, "date": date});
        let sent = [
            row("s1", "<other@x>", "t9", "2026-12-06T10:05:00.000Z"),
            row(
                "s2",
                "<ABC.triage@example.org>",
                "t1",
                "2026-12-06T10:04:00.000Z",
            ),
            row("s3", "<old@x>", "t1", "2026-12-01T10:00:00.000Z"),
        ];
        let since = "2026-12-06T10:00:00.000Z";
        assert_eq!(
            sent_copy(&sent, "<abc.triage@example.org>", "t1", since).as_deref(),
            Some("s2")
        );
        // Rewritten Message-ID: the conversation's message sent since then.
        assert_eq!(
            sent_copy(&sent, "<gone@x>", "t1", since).as_deref(),
            Some("s2")
        );
        assert_eq!(sent_copy(&sent[..1], "<gone@x>", "t1", since), None);
        assert_eq!(sent_copy(&sent[2..], "<gone@x>", "t1", since), None);
    }

    #[test]
    fn a_follow_up_is_waiting_or_owe_with_a_flag_due_on_its_date() {
        assert_eq!(
            follow_up_change("waiting", "2026-12-11T17:00:00Z").unwrap(),
            json!({"categories": ["Waiting"], "followUp": {"status": "flagged", "due": "2026-12-11T17:00:00Z"}})
        );
        assert_eq!(
            follow_up_change("owe", "2026-12-11T17:00:00Z").unwrap()["categories"],
            json!(["Owe"])
        );
        assert_eq!(
            follow_up_change("later", "2026-12-11T17:00:00Z"),
            Err(INVALID)
        );
        assert_eq!(follow_up_change("owe", "Friday"), Err(INVALID));
    }

    #[test]
    fn a_conversation_is_read_back_oldest_first_from_every_folder() {
        let mut store = Store::open_at(&crate::triage::store::scratch("thread")).unwrap();
        let account = "m365:me@example.org";
        let message = |id: &str, date: &str| Message {
            id: id.into(),
            thread_id: "t1".into(),
            date: Some(date.into()),
            flag_status: "notFlagged".into(),
            ..Message::default()
        };
        store
            .put_messages(
                account,
                "inbox",
                &[message("new", "2026-12-05T10:00:00.000Z")],
            )
            .unwrap();
        store
            .put_messages(
                account,
                "sent",
                &[message("mine", "2026-12-04T10:00:00.000Z")],
            )
            .unwrap();
        store
            .put_messages(
                account,
                "inbox",
                &[Message {
                    thread_id: "t2".into(),
                    ..message("other", "2026-12-03T10:00:00.000Z")
                }],
            )
            .unwrap();
        let thread = store.thread(account, "t1").unwrap();
        let seen: Vec<_> = thread
            .iter()
            .map(|(f, m)| (f.as_str(), m.id.as_str()))
            .collect();
        assert_eq!(seen, [("sent", "mine"), ("inbox", "new")]);
    }

    #[test]
    fn a_sender_rule_is_found_by_address_before_domain_and_patterns_are_checked() {
        let rules = vec![
            ("@shop.example".to_owned(), "order".to_owned()),
            ("news@shop.example".to_owned(), "noise".to_owned()),
        ];
        assert_eq!(rule_for(&rules, "News@Shop.example"), Some("noise"));
        assert_eq!(rule_for(&rules, "orders@shop.example"), Some("order"));
        assert_eq!(rule_for(&rules, "orders@other.example"), None);
        assert_eq!(rule_for(&rules, ""), None);
        assert_eq!(pattern(" A@B.example "), Some("a@b.example".into()));
        assert_eq!(pattern("@b.example"), Some("@b.example".into()));
        for bad in ["b.example", "a@b", "a b@c.example", "a@@c.example", "@", ""] {
            assert_eq!(pattern(bad), None, "{bad}");
        }
    }

    #[test]
    fn clients_come_first_longest_waiting_first_and_public_domains_keep_the_address() {
        assert_eq!(client_key("Jane@Acme.example"), Some("acme.example".into()));
        assert_eq!(client_key("jane@gmail.com"), Some("jane@gmail.com".into()));
        assert_eq!(client_key("@acme.example"), None);
        assert_eq!(client_key("nobody"), None);
        let clients = vec![
            ("acme.example".to_owned(), String::new()),
            ("jane@gmail.com".to_owned(), String::new()),
        ];
        assert_eq!(
            client_of(&clients, "bob@ACME.example"),
            Some("acme.example")
        );
        assert_eq!(
            client_of(&clients, "jane@gmail.com"),
            Some("jane@gmail.com")
        );
        assert_eq!(client_of(&clients, "joe@gmail.com"), None);
        let row = |id: &str, client: bool, oldest: &str| json!({"threadId": id, "client": client, "oldest": oldest});
        let mut list = vec![
            row("new", false, "2026-12-05"),
            row("client-recent", true, "2026-12-04"),
            row("old", false, "2026-12-01"),
            row("client-long", true, "2026-12-02"),
        ];
        prioritize(&mut list);
        let order: Vec<_> = list
            .iter()
            .map(|c| c["threadId"].as_str().unwrap())
            .collect();
        assert_eq!(order, ["client-long", "client-recent", "new", "old"]);
        // A client answered since their oldest message waits from the first one after your reply.
        let mut answered = row("client-answered", true, "2026-12-01");
        answered["clock"] = json!({"since": "2026-12-04T09:00:00Z"});
        let mut list = vec![row("client-recent", true, "2026-12-03"), answered];
        prioritize(&mut list);
        assert_eq!(list[0]["threadId"], "client-recent");
    }

    #[test]
    fn a_clients_clock_counts_working_hours_since_the_oldest_message_you_did_not_answer() {
        let at = |d: u32, h: u32, m: u32| {
            NaiveDate::from_ymd_opt(2026, 12, d)
                .unwrap()
                .and_hms_opt(h, m, 0)
                .unwrap()
        };
        // Mon 7 Dec 2026 is a Monday.
        assert_eq!(working_hours(at(7, 10, 0), at(7, 12, 30)), 2.5);
        assert_eq!(working_hours(at(7, 7, 0), at(7, 20, 0)), 8.0);
        // Friday 16:00 to Monday 10:00: an hour on Friday, an hour on Monday.
        assert_eq!(working_hours(at(11, 16, 0), at(14, 10, 0)), 2.0);
        assert_eq!(working_hours(at(12, 10, 0), at(13, 18, 0)), 0.0);
        assert_eq!(working_hours(at(14, 12, 0), at(7, 12, 0)), 0.0);

        let local = |d: u32, h: u32| {
            Local
                .from_local_datetime(&at(d, h, 0))
                .earliest()
                .unwrap()
                .with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let dates = json!([local(7, 9), local(8, 9), local(8, 13)]);
        // Never answered: from Monday 09:00 to Tuesday 14:00 is 8 + 5 hours.
        let open = clock(&dates, None, at(8, 14, 0));
        assert_eq!(open["hours"], 13.0);
        assert_eq!(open["over"], true);
        assert_eq!(open["since"], local(7, 9));
        // You answered on Monday evening: the wait starts with Tuesday's first message.
        let answered = local(7, 20);
        let later = clock(&dates, Some(answered.as_str()), at(8, 14, 0));
        assert_eq!(
            (
                later["since"].clone(),
                later["hours"].clone(),
                later["over"].clone()
            ),
            (json!(local(8, 9)), json!(5.0), json!(false))
        );
        // Answered after everything: nothing waits.
        assert_eq!(
            clock(&dates, Some(local(8, 15).as_str()), at(8, 16, 0)),
            Value::Null
        );
    }

    #[test]
    fn a_new_sender_is_one_never_corresponded_with_and_without_a_rule() {
        let known: std::collections::HashSet<String> = ["ann@y.org".to_owned()].into();
        let rules = vec![("@shop.example".to_owned(), "screened_in".to_owned())];
        let account = "m365:me@example.org";
        assert!(new_sender(&known, &rules, account, "New@Z.org"));
        assert!(!new_sender(&known, &rules, account, "ANN@y.org"));
        assert!(!new_sender(&known, &rules, account, "orders@shop.example"));
        assert!(!new_sender(&known, &rules, account, "me@example.org"));
        assert!(!new_sender(&known, &rules, account, ""));
    }
}
