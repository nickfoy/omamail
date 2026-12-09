//! The background runner (docs/TRIAGE.md, "Automation and pre-triage"): `run {accountId}` reads a
//! mailbox's Inbox once and does what needs nobody:
//!
//! - files conversations a sender rule covers (`source: rule`) and those in the automatic band
//!   (`source: auto`, only for decisions you turned automation on for);
//! - archives the mail of trips that ended before today, keeping `Travel`;
//! - says what to tell you, once per message: exceptions (from senders you know), new mail in
//!   conversations you watch, and clients waiting past their response target (`clock`).
//!
//! It also clears the follow-ups on sent mail that were answered (`followups::sweep`), and
//! reads new mail for the commitment ledger (`ledger::ensure`).
//!
//! It answers `{filed: [{threadId, decision, source, subject}], notify: [{kind, threadId,
//! messageId, subject, from, detail}], piles: {decision: count}, needsYou, complete,
//! followUps: {open, unset, cleared}, commitmentsRead}`. It never
//! sends, replies, answers an invitation or acts on a client's mail.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::store::Store;

const INVALID: &str = "invalid_params";

fn strings(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

pub(super) async fn run(params: &Value) -> Result<Value, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map.keys().any(|k| k != "accountId") {
        return Err(INVALID);
    }
    let account = map
        .get("accountId")
        .and_then(Value::as_str)
        .filter(|a| a.starts_with("m365:"))
        .ok_or(INVALID)?
        .to_owned();
    let (summaries, complete) = super::queue::inbox(&account).await?;
    // New mail is read by OpenAI before anything is piled or filed.
    super::classify::ensure(&account, &super::queue::conversations(&summaries, false)).await;
    let answer = super::queue::build(&account, &summaries, complete, false, true)?;
    let mut filed: Vec<Value> = Vec::new();

    let mut file = async |c: &Value, decision: &str, source: &str| {
        let mut request = json!({
            "accountId": account,
            "threadId": c["threadId"],
            "ids": c["ids"],
            "decision": decision,
            "source": source,
        });
        if source == "auto" {
            request["suggested"] = c["suggestion"]["decision"].clone();
            request["confidence"] = c["suggestion"]["confidence"].clone();
        }
        if let Ok(done) = super::queue::decide(&request).await
            && !strings(&done["succeededIds"]).is_empty()
        {
            filed.push(json!({
                "threadId": c["threadId"],
                "decision": decision,
                "source": source,
                "subject": c["subject"],
            }));
        }
    };
    for c in strings(&answer["ruled"]) {
        if let Some(rule) = c["rule"].as_str() {
            file(&c, rule, "rule").await;
        }
    }
    let conversations = strings(&answer["conversations"]);
    for c in conversations.iter().filter(|c| c["band"] == "auto") {
        if let Some(decision) = c["suggestion"]["decision"].as_str() {
            file(c, decision, "auto").await;
        }
    }

    // Trips that are over: all their mail leaves the Inbox, filed as Travel.
    let today = chrono::Local::now().date_naive().to_string();
    let over = Store::open()?.trips_over(&today)?;
    for (_, thread, subject) in over.iter().filter(|(a, _, _)| *a == account) {
        let ids: Vec<&str> = summaries
            .iter()
            .filter(|s| s["threadId"].as_str() == Some(thread))
            .filter_map(|s| s["id"].as_str())
            .collect();
        if !ids.is_empty() {
            let trip = json!({"threadId": thread, "ids": ids, "subject": subject});
            file(&trip, "trip", "auto").await;
        }
        // Mail you archived yourself, or that is gone, leaves nothing to wait for.
        Store::open()?.trip_archived(&account, thread)?;
    }

    let store = Store::open()?;
    let mut notify = Vec::new();
    let done: Vec<&Value> = filed.iter().map(|f| &f["threadId"]).collect();
    let mut piles: HashMap<String, u32> = HashMap::new();
    let mut needs_you = 0;
    for c in conversations
        .iter()
        .filter(|c| !done.contains(&&c["threadId"]))
    {
        let latest = c["latestId"].as_str().unwrap_or_default();
        let mut tell = |kind: &str, detail: &str| -> Result<(), &'static str> {
            if store.notice(&account, latest, kind, detail)? {
                notify.push(json!({
                    "kind": kind,
                    "threadId": c["threadId"],
                    "messageId": latest,
                    "subject": c["subject"],
                    "from": c["from"],
                    "snippet": c["snippet"],
                    "detail": detail,
                }));
            }
            Ok(())
        };
        // A stranger's "payment failed" is how phishing starts: it waits in the Screener instead.
        if let Some(exception) = c["exception"].as_str()
            && c["screen"] != true
        {
            tell("exception", exception)?;
        }
        if c["watched"] == true {
            tell("watch", "")?;
        }
        if c["clock"]["over"] == true {
            let hours = c["clock"]["hours"].as_f64().unwrap_or_default();
            tell("clock", &format!("Client waiting {hours:.0} working hours"))?;
        }
        match c["band"].as_str() {
            Some("pile") => {
                let decision = c["suggestion"]["decision"].as_str().unwrap_or_default();
                *piles.entry(decision.to_owned()).or_default() += 1;
            }
            _ => needs_you += 1,
        }
    }
    // Follow-ups whose conversation was answered are cleared; a failure here is no reason the
    // run fails.
    let follow_ups = match super::followups::sweep(&account, false).await {
        Ok(f) => json!({
            "open": f["open"].as_array().map_or(0, Vec::len),
            "unset": f["unset"].as_array().map_or(0, Vec::len),
            "cleared": f["cleared"].as_array().map_or(0, Vec::len),
        }),
        Err(_) => Value::Null,
    };
    // Promises in new mail go in the ledger (a few each pass; nothing changes in Outlook).
    let commitments = super::ledger::ensure(&account).await;
    Ok(json!({
        "filed": filed,
        "notify": notify,
        "followUps": follow_ups,
        "commitmentsRead": commitments,
        "piles": piles,
        "needsYou": needs_you,
        "complete": complete,
    }))
}
