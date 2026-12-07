//! The Daily Digest's store side (docs/TRIAGE.md, "Daily Digest"). Newsletters decided Digest
//! are kept (`kinds::capture`); the app has Claude summarize them at the set time and keeps the
//! result here.
//!
//! - `digestPending {}` lists the kept newsletters no Digest has taken, oldest first, each with
//!   its text (clipped) and links: `{items: [{accountId, messageId, threadId, from, subject, date,
//!   text, links}]}`.
//! - `digestSave {body, items: [{accountId, messageId}]}` keeps a built Digest and marks those
//!   newsletters taken: `{id}`.
//! - `digests {limit?}` lists the latest Digests, newest first, with the votes on their items and
//!   the interest learned from every vote: `{digests: [{id, builtAt, body, opened, votes}],
//!   interest: {topic: score}}`.
//! - `digestOpened {id}`, `digestVote {digestId, item, vote, on, topic?, sources?}`.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::store::Store;

const INVALID: &str = "invalid_params";
const ITEM_TEXT: usize = 4_000;
const BODY_LIMIT: usize = 512 * 1024;

fn object<'a>(
    params: &'a Value,
    keys: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(INVALID);
    }
    Ok(map)
}

fn clip(text: &str, limit: usize) -> &str {
    match text.char_indices().nth(limit) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

pub(super) fn pending(params: &Value) -> Result<Value, &'static str> {
    object(params, &[])?;
    let items: Vec<Value> = Store::open()?
        .pending_digest()?
        .into_iter()
        .map(|i| {
            json!({
                "accountId": i.account,
                "messageId": i.message_id,
                "threadId": i.thread_id,
                "from": {"name": i.from_name, "email": i.from_email},
                "subject": i.subject,
                "date": i.date,
                "text": clip(&i.text, ITEM_TEXT),
                "links": i.links,
            })
        })
        .collect();
    Ok(json!({"items": items}))
}

pub(super) fn save(params: &Value) -> Result<Value, &'static str> {
    let map = object(params, &["body", "items"])?;
    let body = map.get("body").filter(|b| b.is_object()).ok_or(INVALID)?;
    if body.to_string().len() > BODY_LIMIT {
        return Err(INVALID);
    }
    let items: Vec<(String, String)> = map
        .get("items")
        .and_then(Value::as_array)
        .ok_or(INVALID)?
        .iter()
        .map(
            |i| match (i["accountId"].as_str(), i["messageId"].as_str()) {
                (Some(a), Some(m)) => Ok((a.to_owned(), m.to_owned())),
                _ => Err(INVALID),
            },
        )
        .collect::<Result<_, _>>()?;
    let id = Store::open()?.save_digest(body, &items)?;
    Ok(json!({"id": id}))
}

/// How much you liked each topic: up, more and save count for it, down against it.
pub(super) fn interest(votes: &[(i64, i64, String, String, Vec<String>)]) -> HashMap<String, i64> {
    let mut score: HashMap<String, i64> = HashMap::new();
    for (_, _, vote, topic, _) in votes {
        if topic.is_empty() {
            continue;
        }
        *score.entry(topic.clone()).or_default() += if vote == "down" { -1 } else { 1 };
    }
    score
}

pub(super) fn list(params: &Value) -> Result<Value, &'static str> {
    let map = object(params, &["limit"])?;
    let limit = match map.get("limit") {
        None | Some(Value::Null) => 7,
        Some(v) => v.as_i64().filter(|l| (1..=60).contains(l)).ok_or(INVALID)?,
    };
    let store = Store::open()?;
    let votes = store.votes()?;
    let digests: Vec<Value> = store
        .digests(limit)?
        .into_iter()
        .map(|(id, built_at, body, opened)| {
            let mine: Vec<Value> = votes
                .iter()
                .filter(|v| v.0 == id)
                .map(|v| json!({"item": v.1, "vote": v.2}))
                .collect();
            json!({"id": id, "builtAt": built_at, "body": body, "opened": opened, "votes": mine})
        })
        .collect();
    Ok(json!({"digests": digests, "interest": interest(&votes)}))
}

pub(super) fn opened(params: &Value) -> Result<Value, &'static str> {
    let map = object(params, &["id"])?;
    let id = map.get("id").and_then(Value::as_i64).ok_or(INVALID)?;
    Store::open()?.digest_opened(id)?;
    Ok(json!({"id": id}))
}

pub(super) fn vote(params: &Value) -> Result<Value, &'static str> {
    let map = object(
        params,
        &["digestId", "item", "vote", "on", "topic", "sources"],
    )?;
    let digest = map.get("digestId").and_then(Value::as_i64).ok_or(INVALID)?;
    let item = map
        .get("item")
        .and_then(Value::as_i64)
        .filter(|i| *i >= 0)
        .ok_or(INVALID)?;
    let vote = map
        .get("vote")
        .and_then(Value::as_str)
        .filter(|v| matches!(*v, "up" | "down" | "more" | "save"))
        .ok_or(INVALID)?;
    let on = map.get("on").and_then(Value::as_bool).ok_or(INVALID)?;
    let topic = map.get("topic").and_then(Value::as_str).unwrap_or_default();
    let sources: Vec<String> = map
        .get("sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .take(20)
        .collect();
    Store::open()?.vote(digest, item, vote, clip(topic, 100), &sources, on)?;
    Ok(json!({"digestId": digest, "item": item, "vote": vote, "on": on}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interest_counts_every_kind_of_liking_and_down_against() {
        let v = |vote: &str, topic: &str| (1, 0, vote.to_owned(), topic.to_owned(), vec![]);
        let score = interest(&[
            v("up", "AI"),
            v("more", "AI"),
            v("down", "AI"),
            v("down", "Sport"),
            v("up", ""),
        ]);
        assert_eq!(score.get("AI"), Some(&1));
        assert_eq!(score.get("Sport"), Some(&-1));
        assert_eq!(score.len(), 2);
    }
}
