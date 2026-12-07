//! Learning (docs/TRIAGE.md, "Learning and confidence"): a suggested decision for each queued
//! conversation, how sure it is, and why.
//!
//! - **What it learns from.** Every received message the store holds. Your Triage decisions count
//!   three times as much as what history implies, and a sender rule's once: replied (you sent a
//!   message in the conversation after it) is Reply; filed with a kind or state category is that
//!   decision; flagged is Act; archived or deleted unread is Noise, or Orders, Travel or Finance
//!   when its subject plainly says so (`kinds::kind_hint`). Anything else teaches nothing.
//!   Undone decisions are not read, and Skip is never one.
//! - **The model** is a multinomial naive Bayes over the sender's address and domain, the mailbox,
//!   whether you were in To or Cc, whether the sender is a client, and the subject's words.
//! - **Confidence is measured, not claimed.** Five-fold cross-validation over the same history
//!   (folds by conversation) records how often each suggestion was right at each level of the
//!   model's own score; the confidence shown is that rate, and none is shown below ten samples.
//! - **The reason** is the plainest evidence that agrees with the suggestion: what you did with
//!   this sender's or domain's mail, else the subject word that most points to it.
//!
//! What it learned is kept in memory and read again when the store's messages or decisions change.
//! `client_suggestions` proposes client domains from the same history: domains you replied to in
//! at least half of five or more conversations.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::store::{Example, Store};

/// The decisions a suggestion can be.
pub(super) const LABELS: [&str; 11] = [
    "reply", "noise", "digest", "know", "order", "finance", "act", "bill", "watch", "travel",
    "done",
];
const N: usize = LABELS.len();
const YOURS: f64 = 3.0;
const IMPLIED: f64 = 1.0;
const ALPHA: f64 = 0.5;
const FOLDS: u64 = 5;
/// Upper edges of the model-score bands calibration measures.
const BANDS: [f64; 8] = [0.5, 0.7, 0.8, 0.9, 0.95, 0.99, 0.999, 1.01];
const MEASURED: f64 = 10.0;
/// Words that say nothing about a message: common ones, and the tags mail servers add.
const STOP: [&str; 16] = [
    "the", "and", "for", "you", "your", "with", "from", "this", "that", "are", "our", "has",
    "have", "was", "external", "internal",
];

fn index(label: &str) -> Option<usize> {
    LABELS.iter().position(|l| *l == label)
}

/// What a message teaches, and how much: `None` teaches nothing.
pub(super) fn label(e: &Example) -> Option<(usize, f64)> {
    if let Some((decision, source)) = &e.decided {
        let weight = if source == "you" { YOURS } else { IMPLIED };
        return index(decision).map(|i| (i, weight));
    }
    if e.replied {
        return Some((0, IMPLIED));
    }
    for (category, decision) in [
        ("Finance", "finance"),
        ("Orders", "order"),
        ("Know", "know"),
        ("Travel", "travel"),
        ("Act", "act"),
        ("Watch", "watch"),
    ] {
        if e.categories
            .iter()
            .any(|c| c.eq_ignore_ascii_case(category))
        {
            return index(decision).map(|i| (i, IMPLIED));
        }
    }
    if e.flagged {
        return index("act").map(|i| (i, IMPLIED));
    }
    // Filed unread: Noise, unless its subject plainly says it was an order, a trip or a
    // statement, which are also filed unread but are not Noise.
    if (e.folder == "archive" || e.folder == "trash") && e.unread {
        let kind = super::kinds::kind_hint(&e.subject).unwrap_or("noise");
        return index(kind).map(|i| (i, IMPLIED));
    }
    None
}

fn domain(email: &str) -> &str {
    email.rsplit_once('@').map(|(_, d)| d).unwrap_or("")
}

/// A subject's words: lower case, three to twenty letters or digits, not only digits.
pub(super) fn words(subject: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for word in subject
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| (3..=20).contains(&w.chars().count()))
        .filter(|w| !w.chars().all(|c| c.is_ascii_digit()))
        .filter(|w| !STOP.contains(w) && !matches!(*w, "fwd"))
    {
        if !seen.iter().any(|s: &String| s == word) {
            seen.push(word.to_owned());
        }
        if seen.len() == 12 {
            break;
        }
    }
    seen
}

/// What the model reads of a message.
pub(super) fn features(
    account: &str,
    from: &str,
    to: &[String],
    cc: &[String],
    subject: &str,
    client: bool,
) -> Vec<String> {
    let from = from.trim().to_lowercase();
    let own = account
        .strip_prefix("m365:")
        .unwrap_or(account)
        .to_lowercase();
    let has = |list: &[String]| list.iter().any(|a| a.trim().eq_ignore_ascii_case(&own));
    let position = if has(to) {
        "to"
    } else if has(cc) {
        "cc"
    } else {
        "other"
    };
    let mut found = vec![
        format!("from:{from}"),
        format!("domain:{}", domain(&from)),
        format!("mailbox:{account}"),
        format!("position:{position}"),
    ];
    if client {
        found.push("client".into());
    }
    found.extend(words(subject).into_iter().map(|w| format!("word:{w}")));
    found
}

#[derive(Default)]
pub(super) struct Model {
    weight: [f64; N],
    totals: [f64; N],
    counts: HashMap<String, [f64; N]>,
}

impl Model {
    pub(super) fn train<'a>(rows: impl Iterator<Item = (&'a [String], usize, f64)>) -> Model {
        let mut model = Model::default();
        for (features, label, weight) in rows {
            model.weight[label] += weight;
            for feature in features {
                model.counts.entry(feature.clone()).or_insert([0.0; N])[label] += weight;
                model.totals[label] += weight;
            }
        }
        model
    }

    /// The model's probability for each decision; `None` before it has learned anything.
    pub(super) fn predict(&self, features: &[String]) -> Option<[f64; N]> {
        let all: f64 = self.weight.iter().sum();
        if all == 0.0 {
            return None;
        }
        let vocabulary = self.counts.len().max(1) as f64;
        let mut score = [f64::NEG_INFINITY; N];
        for (label, slot) in score.iter_mut().enumerate() {
            if self.weight[label] == 0.0 {
                continue;
            }
            let mut s = (self.weight[label] / all).ln();
            for feature in features {
                if let Some(counts) = self.counts.get(feature) {
                    s += ((counts[label] + ALPHA) / (self.totals[label] + ALPHA * vocabulary)).ln();
                }
            }
            *slot = s;
        }
        let top = score.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let mut p = [0.0; N];
        let mut sum = 0.0;
        for (label, s) in score.iter().enumerate() {
            if s.is_finite() {
                p[label] = (s - top).exp();
                sum += p[label];
            }
        }
        p.iter_mut().for_each(|v| *v /= sum);
        Some(p)
    }
}

fn best(p: &[f64; N]) -> (usize, f64) {
    p.iter()
        .cloned()
        .enumerate()
        .fold((0, -1.0), |a, (i, v)| if v > a.1 { (i, v) } else { a })
}

fn band(score: f64) -> usize {
    BANDS
        .iter()
        .position(|edge| score < *edge)
        .unwrap_or(BANDS.len() - 1)
}

fn fold(thread: &str) -> u64 {
    // FNV-1a: the same conversation always lands in the same fold.
    thread.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    }) % FOLDS
}

/// How often each suggestion was right, by decision and score band: `(weight seen, weight right)`.
#[derive(Default)]
pub(super) struct Calibration {
    bands: HashMap<usize, Vec<(f64, f64)>>,
}

impl Calibration {
    pub(super) fn measure(rows: &[(Vec<String>, usize, f64, String)]) -> Calibration {
        Calibration::measure_each(rows).0
    }

    /// The calibration, and each row's suggestion by the model that did not learn from it.
    pub(super) fn measure_each(
        rows: &[(Vec<String>, usize, f64, String)],
    ) -> (Calibration, Vec<Option<(usize, f64)>>) {
        let mut calibration = Calibration::default();
        let mut each = vec![None; rows.len()];
        for k in 0..FOLDS {
            let model = Model::train(
                rows.iter()
                    .filter(|r| fold(&r.3) != k)
                    .map(|r| (r.0.as_slice(), r.1, r.2)),
            );
            for (at, row) in rows.iter().enumerate().filter(|(_, r)| fold(&r.3) == k) {
                let Some(p) = model.predict(&row.0) else {
                    continue;
                };
                let (top, score) = best(&p);
                each[at] = Some((top, score));
                let slot = &mut calibration
                    .bands
                    .entry(top)
                    .or_insert_with(|| vec![(0.0, 0.0); BANDS.len()])[band(score)];
                slot.0 += row.2;
                if top == row.1 {
                    slot.1 += row.2;
                }
            }
        }
        (calibration, each)
    }

    /// The measured rate for a suggestion at this score: its band's, else its decision's, else
    /// nothing until there are enough samples.
    pub(super) fn confidence(&self, label: usize, score: f64) -> Option<f64> {
        let bands = self.bands.get(&label)?;
        let (seen, right) = bands[band(score)];
        if seen >= MEASURED {
            return Some((right + 1.0) / (seen + 2.0));
        }
        let (seen, right) = bands.iter().fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        (seen >= MEASURED).then(|| (right + 1.0) / (seen + 2.0))
    }
}

/// Days of mail a threshold is replayed over.
pub(super) const REPLAY_DAYS: i64 = 30;

/// What one decision's suggestions would have done over the last `REPLAY_DAYS`, measured on mail
/// the model had not learned from: `total` messages you (or history) decided this way, and by
/// confidence in whole percent, `(suggested, wrong)`: how many it suggested at that confidence and
/// how many of those you decided otherwise.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Replay {
    pub total: u32,
    pub samples: f64,
    pub by_confidence: Vec<(u32, u32, u32)>,
}

impl Replay {
    /// `(would have filed, of which you'd have changed)` at threshold `at`.
    pub(super) fn at(&self, at: f64) -> (u32, u32) {
        let from = (at * 100.0).round() as u32;
        self.by_confidence
            .iter()
            .filter(|(c, _, _)| *c >= from)
            .fold((0, 0), |a, (_, n, w)| (a.0 + n, a.1 + w))
    }
}

/// What was learned from the store at one moment.
pub(super) struct Learned {
    model: Model,
    calibration: Calibration,
    /// Per decision, in `LABELS` order.
    pub(super) replay: Vec<Replay>,
    /// Messages taught, by sender and by domain, per decision.
    senders: HashMap<String, [u32; N]>,
    domains: HashMap<String, [u32; N]>,
}

fn noun(label: &str) -> &'static str {
    match label {
        "digest" => "Digest",
        "know" => "Know",
        "order" => "Orders",
        "finance" => "Finance",
        "bill" => "Bill",
        "travel" => "Travel",
        _ => "",
    }
}

fn phrase(label: &str, k: u32, n: u32, whom: &str) -> String {
    match label {
        "reply" => format!("you replied to {k} of {n} from {whom}"),
        "noise" => format!("{k} of {n} from {whom} went unread or to Noise"),
        "act" => format!("{k} of {n} from {whom} were flagged or Act"),
        "watch" => format!("you watched {k} of {n} from {whom}"),
        "done" => format!("{k} of {n} from {whom} needed nothing from you"),
        other => format!("you filed {k} of {n} from {whom} as {}", noun(other)),
    }
}

impl Learned {
    pub(super) fn from_examples(examples: &[Example], clients: &[(String, String)]) -> Learned {
        let mut rows = Vec::new();
        let mut dates: Vec<String> = Vec::new();
        let mut senders: HashMap<String, [u32; N]> = HashMap::new();
        let mut domains: HashMap<String, [u32; N]> = HashMap::new();
        // Your own mail, from any of your mailboxes, says nothing about other people's.
        let own: HashSet<String> = examples
            .iter()
            .map(|e| {
                e.account
                    .strip_prefix("m365:")
                    .unwrap_or(&e.account)
                    .to_lowercase()
            })
            .collect();
        for e in examples.iter().filter(|e| !own.contains(&e.from)) {
            let Some((label, weight)) = label(e) else {
                continue;
            };
            let client = super::queue::client_of(clients, &e.from).is_some();
            let features = features(&e.account, &e.from, &e.to, &e.cc, &e.subject, client);
            senders.entry(e.from.clone()).or_insert([0; N])[label] += 1;
            domains.entry(domain(&e.from).to_owned()).or_insert([0; N])[label] += 1;
            rows.push((features, label, weight, e.thread_id.clone()));
            dates.push(e.date.clone());
        }
        let model = Model::train(rows.iter().map(|r| (r.0.as_slice(), r.1, r.2)));
        let (calibration, each) = Calibration::measure_each(&rows);
        let since = (chrono::Utc::now() - chrono::Duration::days(REPLAY_DAYS))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut replay = vec![Replay::default(); N];
        let mut buckets: Vec<HashMap<u32, (u32, u32)>> = vec![HashMap::new(); N];
        for (at, row) in rows.iter().enumerate() {
            replay[row.1].samples += row.2;
            if dates[at] < since {
                continue;
            }
            replay[row.1].total += 1;
            let Some((top, score)) = each[at] else {
                continue;
            };
            let Some(confidence) = calibration.confidence(top, score) else {
                continue;
            };
            let slot = buckets[top]
                .entry((confidence * 100.0).floor() as u32)
                .or_default();
            slot.0 += 1;
            if top != row.1 {
                slot.1 += 1;
            }
        }
        for (label, found) in buckets.into_iter().enumerate() {
            let mut list: Vec<(u32, u32, u32)> =
                found.into_iter().map(|(c, (n, w))| (c, n, w)).collect();
            list.sort_unstable();
            replay[label].by_confidence = list;
        }
        Learned {
            model,
            calibration,
            replay,
            senders,
            domains,
        }
    }

    fn reason(&self, from: &str, label: usize, features: &[String]) -> String {
        let name = LABELS[label];
        let from = from.trim().to_lowercase();
        for (counts, whom) in [
            (self.senders.get(&from), "this sender".to_owned()),
            (self.domains.get(domain(&from)), domain(&from).to_owned()),
        ] {
            let Some(counts) = counts else { continue };
            let n: u32 = counts.iter().sum();
            let (top, _) = counts
                .iter()
                .enumerate()
                .fold((0, 0), |a, (i, v)| if *v > a.1 { (i, *v) } else { a });
            if n >= 2 && top == label {
                return phrase(name, counts[label], n, &whom);
            }
        }
        // The subject word that most points to this decision rather than the others.
        let ratio = |counts: &[f64; N]| {
            let here = (counts[label] + ALPHA) / (self.model.totals[label] + ALPHA);
            let rest: f64 = counts.iter().sum::<f64>() - counts[label];
            let rest_total: f64 = self.model.totals.iter().sum::<f64>() - self.model.totals[label];
            here / ((rest + ALPHA) / (rest_total + ALPHA))
        };
        features
            .iter()
            .filter_map(|f| f.strip_prefix("word:").map(|w| (w, f)))
            .filter_map(|(w, f)| self.model.counts.get(f).map(|c| (w, c)))
            .filter(|(_, c)| c[label] >= 3.0)
            .map(|(w, c)| (w, ratio(c)))
            .filter(|(_, r)| *r > 2.0)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(w, _)| format!("subject words like \u{201c}{w}\u{201d}"))
            .unwrap_or_default()
    }

    /// The suggestion for a message: `{decision, confidence, score, reason}`, `confidence` being
    /// null until it is measured.
    pub(super) fn suggest(
        &self,
        account: &str,
        from: &str,
        to: &[String],
        cc: &[String],
        subject: &str,
        client: bool,
    ) -> Option<Value> {
        let features = features(account, from, to, cc, subject, client);
        let p = self.model.predict(&features)?;
        let (label, score) = best(&p);
        Some(json!({
            "decision": LABELS[label],
            "confidence": self.calibration.confidence(label, score),
            "score": score,
            "reason": self.reason(from, label, &features),
        }))
    }
}

type Cached = Option<((i64, i64), Arc<Learned>)>;
static CACHE: Mutex<Cached> = Mutex::new(None);

/// What has been learned, read again only when the store's messages or decisions have changed.
pub(super) fn learned(
    store: &Store,
    clients: &[(String, String)],
) -> Result<Arc<Learned>, &'static str> {
    let size = store.learning_size()?;
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, learned)) = cache.as_ref()
        && *at == size
    {
        return Ok(learned.clone());
    }
    let learned = Arc::new(Learned::from_examples(&store.examples()?, clients));
    *cache = Some((size, learned.clone()));
    Ok(learned)
}

/// Domains worth adding to the client list: replied to in at least half of five or more of their
/// conversations, and not a public mail service, one of your own domains, or a client already.
pub(super) fn client_suggestions(
    examples: &[Example],
    clients: &[(String, String)],
    public: &[&str],
) -> Vec<Value> {
    let own: HashSet<&str> = examples
        .iter()
        .map(|e| domain(e.account.strip_prefix("m365:").unwrap_or(&e.account)))
        .collect();
    let mut threads: HashMap<&str, (HashSet<&str>, HashSet<&str>)> = HashMap::new();
    for e in examples {
        let d = domain(&e.from);
        if d.is_empty() || own.contains(d) || public.contains(&d) {
            continue;
        }
        let entry = threads.entry(d).or_default();
        entry.0.insert(&e.thread_id);
        if e.replied {
            entry.1.insert(&e.thread_id);
        }
    }
    let mut found: Vec<(&str, usize, usize)> = threads
        .into_iter()
        .map(|(d, (all, replied))| (d, replied.len(), all.len()))
        .filter(|(d, replied, all)| {
            *all >= 5 && replied * 2 >= *all && !clients.iter().any(|(key, _)| key == d)
        })
        .collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    found
        .into_iter()
        .take(10)
        .map(|(d, replied, all)| json!({"key": d, "replied": replied, "threads": all}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn received(id: &str, from: &str, subject: &str) -> Example {
        Example {
            account: "m365:me@example.org".into(),
            id: id.into(),
            thread_id: format!("t{id}"),
            folder: "archive".into(),
            from: from.into(),
            to: vec!["me@example.org".into()],
            subject: subject.into(),
            ..Example::default()
        }
    }

    #[test]
    fn history_teaches_what_you_did_and_your_decisions_count_most() {
        let mut e = received("1", "a@x.org", "Hi");
        assert_eq!(label(&e), None);
        e.unread = true;
        assert_eq!(label(&e), Some((1, IMPLIED)));
        e.flagged = true;
        assert_eq!(label(&e), Some((6, IMPLIED)));
        e.categories = vec!["finance".into()];
        assert_eq!(label(&e), Some((5, IMPLIED)));
        e.replied = true;
        assert_eq!(label(&e), Some((0, IMPLIED)));
        e.decided = Some(("know".into(), "you".into()));
        assert_eq!(label(&e), Some((3, YOURS)));
        e.decided = Some(("invite".into(), "you".into()));
        assert_eq!(label(&e), None);
        // An order or a trip you never opened is filed, not Noise.
        let mut order = received("3", "ship@shop.example", "Your order has shipped");
        order.unread = true;
        assert_eq!(label(&order), Some((4, IMPLIED)));
        let mut trip = received("4", "air@delta.example", "Check in for your flight");
        trip.unread = true;
        assert_eq!(label(&trip), Some((9, IMPLIED)));
        let mut inbox = received("2", "a@x.org", "Hi");
        inbox.folder = "inbox".into();
        inbox.unread = true;
        assert_eq!(label(&inbox), None);
    }

    #[test]
    fn features_name_the_sender_the_mailbox_your_place_and_the_subject_words() {
        let f = features(
            "m365:me@example.org",
            "Bob@Shop.example",
            &[],
            &["ME@example.org".into()],
            "Re: Your order 12345 has shipped!",
            true,
        );
        assert_eq!(
            f,
            [
                "from:bob@shop.example",
                "domain:shop.example",
                "mailbox:m365:me@example.org",
                "position:cc",
                "client",
                "word:order",
                "word:shipped",
            ]
        );
    }

    #[test]
    fn a_suggestion_is_learned_measured_and_explained() {
        let mut examples = Vec::new();
        for i in 0..40 {
            let mut news = received(&format!("n{i}"), "news@shop.example", "Weekly deals inside");
            news.unread = true;
            examples.push(news);
            let mut client = received(&format!("c{i}"), "ann@client.example", "Contract question");
            client.replied = true;
            examples.push(client);
        }
        let learned = Learned::from_examples(&examples, &[]);
        let news = learned
            .suggest(
                "m365:me@example.org",
                "news@shop.example",
                &[],
                &[],
                "Weekly deals",
                false,
            )
            .unwrap();
        assert_eq!(news["decision"], "noise");
        assert!(news["confidence"].as_f64().unwrap() > 0.9);
        assert_eq!(
            news["reason"],
            "40 of 40 from this sender went unread or to Noise"
        );
        let other = learned
            .suggest(
                "m365:me@example.org",
                "bob@client.example",
                &[],
                &[],
                "Contract",
                false,
            )
            .unwrap();
        assert_eq!(other["decision"], "reply");
        assert_eq!(
            other["reason"],
            "you replied to 40 of 40 from client.example"
        );
        let empty = Learned::from_examples(&[], &[]);
        assert!(
            empty
                .suggest("m365:me@example.org", "a@b.c", &[], &[], "x", false)
                .is_none()
        );
    }

    #[test]
    fn a_threshold_is_replayed_over_the_last_thirty_days_of_unseen_mail() {
        let recent = (chrono::Utc::now() - chrono::Duration::days(2)).to_rfc3339();
        let mut examples = Vec::new();
        for i in 0..60 {
            let mut news = received(&format!("n{i}"), "news@shop.example", "Weekly deals inside");
            news.unread = true;
            news.date = recent.clone();
            examples.push(news);
            let mut client = received(&format!("c{i}"), "ann@client.example", "Contract question");
            client.replied = true;
            // Old mail teaches, but is not replayed.
            client.date = "2020-01-01T00:00:00Z".into();
            examples.push(client);
        }
        // One you answered although its sender is usually Noise.
        examples[0].unread = false;
        examples[0].replied = true;
        let learned = Learned::from_examples(&examples, &[]);
        let noise = &learned.replay[1];
        assert_eq!(noise.total, 59);
        let (filed, wrong) = noise.at(0.5);
        assert_eq!((filed, wrong), (60, 1));
        assert_eq!(noise.at(1.01), (0, 0));
        let reply = &learned.replay[0];
        assert_eq!(reply.total, 1);
        assert!(reply.samples >= 60.0);
    }

    #[test]
    fn confidence_is_only_shown_once_measured() {
        let mut c = Calibration::default();
        assert_eq!(c.confidence(1, 0.99), None);
        c.bands.insert(1, vec![(0.0, 0.0); BANDS.len()]);
        c.bands.get_mut(&1).unwrap()[band(0.995)] = (18.0, 17.0);
        assert_eq!(c.confidence(1, 0.995), Some(0.9));
        c.bands.get_mut(&1).unwrap()[band(0.6)] = (2.0, 1.0);
        assert_eq!(c.confidence(1, 0.6), Some(19.0 / 22.0));
    }

    #[test]
    fn client_domains_are_proposed_from_replies_never_public_or_own_or_listed() {
        let mut examples = Vec::new();
        for (d, replied) in [
            ("acme.example", 4),
            ("quiet.example", 1),
            ("gmail.com", 5),
            ("example.org", 5),
        ] {
            for i in 0..5 {
                let mut e = received(&format!("{d}{i}"), &format!("x@{d}"), "Hello");
                e.replied = i < replied;
                examples.push(e);
            }
        }
        let found = client_suggestions(&examples, &[], &["gmail.com"]);
        assert_eq!(
            found,
            [json!({"key": "acme.example", "replied": 4, "threads": 5})]
        );
        let listed = vec![("acme.example".to_owned(), String::new())];
        assert!(client_suggestions(&examples, &listed, &["gmail.com"]).is_empty());
    }
}
