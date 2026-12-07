//! Pre-triage (docs/TRIAGE.md, "Automation and pre-triage"): each queued conversation's band, the
//! thresholds that decide it, and what the runner did.
//!
//! - **Bands.** A suggestion at or above its decision's pile threshold waits in that decision's
//!   pile for *Accept all*; at or above its automatic threshold, with automation on for that
//!   decision, the runner files it without asking and lists it in *Auto-triaged*. Everything else
//!   is one at a time. Only filing decisions have piles: Reply, Act and Bill always need you.
//! - **Never automated:** a new sender (the Screener asks first), a client, a sender marked *Never
//!   automate*, new mail in a watched conversation, and any exception (`kinds::exception`), which
//!   also tells you at once.
//! - **Guard rail.** A decision pauses its automation while the conversations you took back in the
//!   last 7 days are at least `PAUSE_AFTER` and more than twice what its threshold allows.
//! - `automation {}` answers each decision's setting, whether it is paused, its last 7 days, and
//!   its replay: what each threshold would have done over the last 30 days. `setAutomation
//!   {decision, automatic, autoAt, pileAt}` changes one. `automated {days?}` lists what the
//!   runner and sender rules filed, newest first, for one-click undo.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::store::{Setting, Store};

const INVALID: &str = "invalid_params";
/// Filing decisions with a pile, and their default automatic and pile thresholds. Automation
/// starts off for every one of them: piles first, and you turn automation on when the replay
/// shows it would have been right.
pub(super) const PILES: [(&str, f64, f64); 8] = [
    ("noise", 0.92, 0.7),
    ("done", 0.92, 0.7),
    ("digest", 0.9, 0.7),
    ("order", 0.9, 0.7),
    ("finance", 0.9, 0.7),
    ("know", 0.9, 0.7),
    ("travel", 0.9, 0.7),
    ("watch", 0.9, 0.7),
];
const PAUSE_AFTER: i64 = 3;
/// How sure OpenAI must be to pile a conversation your history would decide differently.
const OPENAI_ALONE: f64 = 0.9;
const WEEK_DAYS: i64 = 7;
const LOWEST_AUTO: f64 = 0.8;
const LOWEST_PILE: f64 = 0.5;

fn ago(days: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::days(days))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Every pile decision's setting: what you set, else its default.
pub(super) fn settings(store: &Store) -> Result<Vec<Setting>, &'static str> {
    let set = store.settings()?;
    Ok(PILES
        .iter()
        .map(|(decision, auto_at, pile_at)| {
            set.iter()
                .find(|s| s.decision == *decision)
                .cloned()
                .unwrap_or(Setting {
                    decision: (*decision).to_owned(),
                    automatic: false,
                    auto_at: *auto_at,
                    pile_at: *pile_at,
                })
        })
        .collect())
}

/// Whether a decision's automation is paused by the guard rail.
pub(super) fn paused(setting: &Setting, week: (i64, i64)) -> bool {
    let (filed, undone) = week;
    undone >= PAUSE_AFTER && undone as f64 > 2.0 * filed as f64 * (1.0 - setting.auto_at) + 1e-9
}

/// What pre-triage knows of the decisions, read once per queue.
pub(super) struct Bands {
    settings: Vec<Setting>,
    week: HashMap<String, (i64, i64)>,
}

impl Bands {
    pub(super) fn read(store: &Store) -> Result<Bands, &'static str> {
        Ok(Bands {
            settings: settings(store)?,
            week: store.corrections(&ago(WEEK_DAYS))?,
        })
    }

    /// A queued conversation's band: `auto`, `pile` or `you`. `never` says its sender is marked
    /// *Never automate*.
    pub(super) fn band(&self, c: &Value, never: bool) -> &'static str {
        // Still being read by OpenAI: nothing is piled or filed on learning's word alone.
        if c["screen"] == true
            || c["watched"] == true
            || !c["exception"].is_null()
            || c["reading"] == true
        {
            return "you";
        }
        let suggestion = &c["suggestion"];
        let (Some(decision), Some(confidence)) = (
            suggestion["decision"].as_str(),
            suggestion["confidence"].as_f64(),
        ) else {
            return "you";
        };
        let Some(setting) = self.settings.iter().find(|s| s.decision == decision) else {
            return "you";
        };
        // An order, a trip or a statement is never let go as Noise, whatever the model says.
        if decision == "noise" && !c["kind"].is_null() {
            return "you";
        }
        // OpenAI's own percentages are not measured: a pile on its word alone needs it very sure,
        // and never takes mail your history says to answer, or from someone you write to.
        if suggestion["by"] == "openai" {
            let learned = c["learned"]["decision"].as_str();
            if learned == Some("reply") || c["correspondent"] == true {
                return "you";
            }
            if learned != Some(decision) && confidence < OPENAI_ALONE.max(setting.pile_at) {
                return "you";
            }
        }
        let week = self.week.get(decision).copied().unwrap_or_default();
        // OpenAI files nothing on its own: learning from your own decisions must agree.
        let agreed = suggestion["by"] != "openai" || c["learned"]["decision"] == decision;
        if setting.automatic
            && agreed
            && confidence >= setting.auto_at
            && !paused(setting, week)
            && !never
            && c["client"] != true
        {
            "auto"
        } else if confidence >= setting.pile_at {
            "pile"
        } else {
            "you"
        }
    }
}

pub(super) fn automation(params: &Value) -> Result<Value, &'static str> {
    if !params.as_object().is_some_and(serde_json::Map::is_empty) && !params.is_null() {
        return Err(INVALID);
    }
    let store = Store::open()?;
    let clients = store.clients()?;
    let learned = super::learn::learned(&store, &clients).ok();
    let week = store.corrections(&ago(WEEK_DAYS))?;
    let list: Vec<Value> = settings(&store)?
        .into_iter()
        .map(|s| {
            let (filed, undone) = week.get(&s.decision).copied().unwrap_or_default();
            let replay = learned.as_ref().and_then(|l| {
                let at = super::learn::LABELS.iter().position(|l| *l == s.decision)?;
                Some(l.replay[at].clone())
            });
            json!({
                "decision": s.decision,
                "automatic": s.automatic,
                "autoAt": s.auto_at,
                "pileAt": s.pile_at,
                "paused": paused(&s, (filed, undone)),
                "week": {"filed": filed, "undone": undone},
                "replay": replay.map(|r| json!({
                    "total": r.total,
                    "samples": r.samples,
                    "byConfidence": r.by_confidence.iter().map(|(c, n, w)| json!([c, n, w])).collect::<Vec<_>>(),
                })),
            })
        })
        .collect();
    Ok(json!({"decisions": list, "days": super::learn::REPLAY_DAYS}))
}

pub(super) fn set_automation(params: &Value) -> Result<Value, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map
        .keys()
        .any(|k| !matches!(k.as_str(), "decision" | "automatic" | "autoAt" | "pileAt"))
    {
        return Err(INVALID);
    }
    let decision = map.get("decision").and_then(Value::as_str).ok_or(INVALID)?;
    if !PILES.iter().any(|(d, _, _)| *d == decision) {
        return Err(INVALID);
    }
    let automatic = map
        .get("automatic")
        .and_then(Value::as_bool)
        .ok_or(INVALID)?;
    let auto_at = map.get("autoAt").and_then(Value::as_f64).ok_or(INVALID)?;
    let pile_at = map.get("pileAt").and_then(Value::as_f64).ok_or(INVALID)?;
    if !(LOWEST_AUTO..1.0).contains(&auto_at) || !(LOWEST_PILE..=auto_at).contains(&pile_at) {
        return Err(INVALID);
    }
    let setting = Setting {
        decision: decision.to_owned(),
        automatic,
        auto_at,
        pile_at,
    };
    Store::open()?.set_setting(&setting)?;
    Ok(json!({"decision": decision, "automatic": automatic, "autoAt": auto_at, "pileAt": pile_at}))
}

/// What the runner and sender rules filed in the last `days` (default 7), one entry per
/// conversation and decision, newest first.
pub(super) fn automated(params: &Value) -> Result<Value, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map.keys().any(|k| k != "days") {
        return Err(INVALID);
    }
    let days = match map.get("days") {
        None | Some(Value::Null) => WEEK_DAYS,
        Some(v) => v.as_i64().filter(|d| (1..=90).contains(d)).ok_or(INVALID)?,
    };
    let taken = Store::open()?.taken(&ago(days))?;
    let mut list: Vec<Value> = Vec::new();
    let mut at: HashMap<(String, String, String), usize> = HashMap::new();
    for t in taken {
        let key = (t.account.clone(), t.thread_id.clone(), t.decision.clone());
        match at.get(&key) {
            Some(&i) => {
                let entry = &mut list[i];
                entry["decisionIds"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(t.id));
                if !t.undone {
                    entry["undone"] = json!(false);
                }
            }
            None => {
                at.insert(key, list.len());
                list.push(json!({
                    "accountId": t.account,
                    "threadId": t.thread_id,
                    "decision": t.decision,
                    "source": t.source,
                    "confidence": t.confidence,
                    "decidedAt": t.decided_at,
                    "subject": t.subject,
                    "from": {"name": t.from_name, "email": t.from_email},
                    "decisionIds": [t.id],
                    "undone": t.undone,
                }));
            }
        }
    }
    Ok(json!({"conversations": list, "days": days}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bands(automatic: bool, week: (i64, i64)) -> Bands {
        Bands {
            settings: PILES
                .iter()
                .map(|(d, a, p)| Setting {
                    decision: (*d).into(),
                    automatic,
                    auto_at: *a,
                    pile_at: *p,
                })
                .collect(),
            week: HashMap::from([("noise".to_owned(), week)]),
        }
    }

    fn conversation(decision: &str, confidence: f64) -> Value {
        json!({"suggestion": {"decision": decision, "confidence": confidence}, "exception": null})
    }

    #[test]
    fn a_confident_filing_suggestion_piles_and_is_only_automatic_once_turned_on() {
        let off = bands(false, (0, 0));
        assert_eq!(off.band(&conversation("noise", 0.97), false), "pile");
        assert_eq!(off.band(&conversation("noise", 0.6), false), "you");
        assert_eq!(off.band(&conversation("reply", 0.99), false), "you");
        assert_eq!(off.band(&conversation("act", 0.99), false), "you");
        let on = bands(true, (0, 0));
        assert_eq!(on.band(&conversation("noise", 0.97), false), "auto");
        assert_eq!(on.band(&conversation("noise", 0.91), false), "pile");
        // Never automated: a never-automate sender, a client, a new sender, an exception, a
        // watched conversation. Those still pile, except what needs you.
        assert_eq!(on.band(&conversation("noise", 0.97), true), "pile");
        let mut client = conversation("noise", 0.97);
        client["client"] = json!(true);
        assert_eq!(on.band(&client, false), "pile");
        for key in ["screen", "watched"] {
            let mut c = conversation("noise", 0.97);
            c[key] = json!(true);
            assert_eq!(on.band(&c, false), "you");
        }
        let mut c = conversation("order", 0.97);
        c["exception"] = json!("Delivery problem");
        assert_eq!(on.band(&c, false), "you");
        let mut order = conversation("noise", 0.99);
        order["kind"] = json!("order");
        assert_eq!(on.band(&order, false), "you");
        let unmeasured = json!({"suggestion": {"decision": "noise", "confidence": null}});
        assert_eq!(on.band(&unmeasured, false), "you");
    }

    #[test]
    fn openai_piles_on_its_own_but_files_automatically_only_when_learning_agrees() {
        let on = bands(true, (0, 0));
        let read = |decision: &str, confidence: f64, learned: &str| {
            let mut c = conversation(decision, confidence);
            c["suggestion"]["by"] = json!("openai");
            c["learned"] = json!({"decision": learned, "confidence": 0.8});
            c
        };
        assert_eq!(on.band(&read("order", 0.97, "noise"), false), "pile");
        assert_eq!(on.band(&read("order", 0.97, "order"), false), "auto");
        // Agreeing, it piles at the usual threshold; disagreeing, only when OpenAI is very sure.
        assert_eq!(on.band(&read("done", 0.75, "done"), false), "pile");
        assert_eq!(on.band(&read("done", 0.75, "noise"), false), "you");
        assert_eq!(on.band(&read("done", 0.93, "noise"), false), "pile");
        // Never: your history says Reply, or you write to the sender.
        assert_eq!(on.band(&read("done", 0.99, "reply"), false), "you");
        let mut brother = read("done", 0.99, "done");
        brother["correspondent"] = json!(true);
        assert_eq!(on.band(&brother, false), "you");
        // Not read yet: it waits for you rather than pile on learning's word.
        let mut reading = conversation("noise", 0.99);
        reading["reading"] = json!(true);
        assert_eq!(on.band(&reading, false), "you");
    }

    #[test]
    fn automation_pauses_when_you_take_back_more_than_its_threshold_allows() {
        let setting = Setting {
            decision: "noise".into(),
            automatic: true,
            auto_at: 0.92,
            pile_at: 0.7,
        };
        assert!(!paused(&setting, (100, 2)));
        assert!(!paused(&setting, (100, 16)));
        assert!(paused(&setting, (100, 17)));
        assert!(paused(&setting, (10, 3)));
        assert_eq!(
            bands(true, (10, 3)).band(&conversation("noise", 0.99), false),
            "pile"
        );
    }
}
