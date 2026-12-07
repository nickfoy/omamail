//! The kinds of mail that file themselves (docs/TRIAGE.md, "Kinds of mail that file themselves"):
//! what is kept of a message when it is decided Digest, Orders or Travel, read from its text.
//!
//! - **Digest**: the newsletter's text and the links it holds, for the next Daily Digest.
//! - **Orders**: the merchant, order number, status, carrier and tracking number, amount and
//!   expected delivery, so the messages of one order read as one line.
//! - **Travel**: when the trip ends (the latest travel date in its mail), so its mail can be
//!   archived the day after; mail with no date ends `TRIP_DEFAULT_DAYS` after it arrived.
//! - **Exceptions**: a cancelled or changed trip, a failed delivery, a declined payment or a
//!   refund problem, which always reach you whatever the automation does.
//!
//! Everything here is read from text with plain patterns. Nothing is fetched and nothing is sent.

use std::sync::LazyLock;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use regex::Regex;
use serde_json::{Value, json};

use super::store::{DigestItem, Order, Store};

/// Days after it arrived that travel mail with no recognizable date is archived.
pub(super) const TRIP_DEFAULT_DAYS: i64 = 14;
const TEXT_LIMIT: usize = 20_000;
const LINKS: usize = 40;

fn any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

const TRAVEL: [&str; 11] = [
    "flight",
    "booking",
    "reservation",
    "trip",
    "itinerary",
    "train",
    "rail",
    "hotel",
    "rental",
    "boarding",
    "check-in",
];

/// What is wrong, when a message reports a problem you must see: `None` for anything else.
pub(super) fn exception(subject: &str, snippet: &str) -> Option<&'static str> {
    let text = format!("{} {}", subject, snippet).to_lowercase();
    if any(&text, &["gate change", "gate changed", "new gate"]) {
        return Some("Gate change");
    }
    if any(&text, &TRAVEL) {
        if any(&text, &["cancelled", "canceled", "cancellation"]) {
            return Some("Travel cancelled");
        }
        if any(
            &text,
            &[
                "delayed",
                "delay ",
                "schedule change",
                "rebooked",
                "rebooking",
                "itinerary change",
                "has changed",
                "time change",
            ],
        ) {
            return Some("Travel changed");
        }
    }
    if any(
        &text,
        &[
            "payment declined",
            "card declined",
            "payment failed",
            "payment was declined",
            "payment unsuccessful",
            "payment was unsuccessful",
            "unable to process your payment",
        ],
    ) {
        return Some("Payment problem");
    }
    if any(
        &text,
        &["delivery", "package", "parcel", "shipment", "courier"],
    ) && any(
        &text,
        &[
            "delivery failed",
            "failed delivery",
            "unsuccessful",
            "unable to deliver",
            "could not be delivered",
            "couldn't deliver",
            "we missed you",
            "missed delivery",
            "held at",
            "returned to sender",
            "delivery exception",
            "delivery attempt",
        ],
    ) {
        return Some("Delivery problem");
    }
    if text.contains("refund") && REFUND_TROUBLE.is_match(&text) {
        return Some("Refund problem");
    }
    None
}

/// Whole words only: "refund issued" is good news.
static REFUND_TROUBLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(denied|rejected|declined|failed|problem|issue|unable)\b").unwrap()
});

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const MONTH: &str = "(january|february|march|april|may|june|july|august|september|october|november|december|jan|feb|mar|apr|jun|jul|aug|sept|sep|oct|nov|dec)";

static ISO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(20\d{2})-(\d{2})-(\d{2})\b").unwrap());
static DAY_MONTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(\d{{1,2}})(?:st|nd|rd|th)?\s+{MONTH}\b\.?,?(?:\s+(20\d{{2}}))?"
    ))
    .unwrap()
});
static MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b{MONTH}\b\.?\s+(\d{{1,2}})(?:st|nd|rd|th)?\b,?(?:\s+(20\d{{2}}))?"
    ))
    .unwrap()
});

fn month(name: &str) -> Option<u32> {
    let name = name.to_lowercase();
    MONTHS
        .iter()
        .position(|m| name.starts_with(m))
        .map(|i| i as u32 + 1)
}

/// A date without a year is the next one on or after a month before `around`.
fn dated(year: Option<i32>, month: u32, day: u32, around: NaiveDate) -> Option<NaiveDate> {
    use chrono::Datelike as _;
    match year {
        Some(year) => NaiveDate::from_ymd_opt(year, month, day),
        None => {
            let this = NaiveDate::from_ymd_opt(around.year(), month, day)?;
            if this < around - Duration::days(30) {
                NaiveDate::from_ymd_opt(around.year() + 1, month, day)
            } else {
                Some(this)
            }
        }
    }
}

/// The dates written in a text, a year after or a month before `around` at most.
pub(super) fn dates(text: &str, around: NaiveDate) -> Vec<NaiveDate> {
    let mut found = Vec::new();
    for c in ISO.captures_iter(text) {
        let (Ok(y), Ok(m), Ok(d)) = (c[1].parse(), c[2].parse(), c[3].parse()) else {
            continue;
        };
        found.extend(NaiveDate::from_ymd_opt(y, m, d));
    }
    for c in DAY_MONTH.captures_iter(text) {
        let year = c.get(3).and_then(|y| y.as_str().parse().ok());
        if let (Ok(day), Some(m)) = (c[1].parse(), month(&c[2])) {
            found.extend(dated(year, m, day, around));
        }
    }
    for c in MONTH_DAY.captures_iter(text) {
        let year = c.get(3).and_then(|y| y.as_str().parse().ok());
        if let (Some(m), Ok(day)) = (month(&c[1]), c[2].parse()) {
            found.extend(dated(year, m, day, around));
        }
    }
    found.retain(|d| *d >= around - Duration::days(30) && *d <= around + Duration::days(365));
    found.sort_unstable();
    found.dedup();
    found
}

/// When a trip ends: the latest travel date its message holds, from the day it arrived on, else
/// `None`.
pub(super) fn trip_end(text: &str, arrived: NaiveDate) -> Option<NaiveDate> {
    dates(text, arrived)
        .into_iter()
        .filter(|d| *d >= arrived)
        .max()
}

static ORDER_NO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\border\s*(?:number|no\.?|#|id|ref(?:erence)?)?\s*[:#]?\s*([A-Z0-9][A-Z0-9-]{4,30})\b").unwrap()
});
static UPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b1Z[0-9A-Z]{16}\b").unwrap());
static USPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b9[2-5]\d{20}\b").unwrap());
static TRACKING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\btracking\s*(?:number|no\.?|#|id)?\s*[:#]?\s*([A-Z0-9]{8,30})\b").unwrap()
});
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[$£€]\s?\d{1,3}(?:,\d{3})*(?:\.\d{2})|\b\d+\.\d{2}\s?(?:USD|GBP|EUR)\b").unwrap()
});
static TOTAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:order |grand )?total\b[^$£€\d\n]{0,30}([$£€]\s?\d{1,3}(?:,\d{3})*(?:\.\d{2}))",
    )
    .unwrap()
});
static EXPECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:arriving|arrives|estimated delivery|expected delivery|delivery date|expected|due)\b[:\s]+(?:on\s+|by\s+)?(?:[a-z]+day,?\s+)?([^\n]{3,30})").unwrap()
});

const CARRIERS: [&str; 12] = [
    "UPS",
    "FedEx",
    "USPS",
    "DHL",
    "DPD",
    "Royal Mail",
    "Evri",
    "Parcelforce",
    "Amazon Logistics",
    "OnTrac",
    "Canada Post",
    "Yodel",
];

/// The order status a message reports.
pub(super) fn order_status(subject: &str, text: &str) -> &'static str {
    let read = |t: &str| -> Option<&'static str> {
        let t = t.to_lowercase();
        if t.contains("refund") {
            return Some("refunded");
        }
        if any(&t, &["cancelled", "canceled"]) {
            return Some("cancelled");
        }
        if any(&t, &["out for delivery", "arriving today"]) {
            return Some("out_for_delivery");
        }
        if t.contains("delivered") && !any(&t, &["will be delivered", "to be delivered"]) {
            return Some("delivered");
        }
        if any(
            &t,
            &[
                "shipped",
                "dispatched",
                "on its way",
                "on the way",
                "in transit",
                "has left",
            ],
        ) {
            return Some("shipped");
        }
        if any(
            &t,
            &[
                "order confirm",
                "thank you for your order",
                "thanks for your order",
                "order received",
                "received your order",
                "order placed",
                "your order",
            ],
        ) {
            return Some("ordered");
        }
        None
    };
    if exception(subject, "").is_some_and(|e| e != "Refund problem") {
        return "problem";
    }
    read(subject)
        .or_else(|| read(&text.chars().take(2_000).collect::<String>()))
        .unwrap_or("receipt")
}

static TRAVEL_SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(flights?|itinerary|boarding pass|check[- ]in|hotel|car rental|e-?ticket|your trip)\b",
    )
    .unwrap()
});
static RECEIPT_SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(receipt|ordered:|order (?:#|no\.?|number|confirmation|of)|your [\w.]+ order|item cancelled|tracking number)").unwrap()
});
static STATEMENT_SUBJECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\be?-?statements?\b").unwrap());

/// The filed kind a subject plainly names: `travel` (a flight, hotel, itinerary), `order` (a
/// confirmation, shipment, delivery, receipt) or `finance` (a statement); `None` for anything
/// else. History reads unread archived mail with it, so an order you never opened teaches Orders,
/// not Noise.
pub(super) fn kind_hint(subject: &str) -> Option<&'static str> {
    let lower = subject.to_lowercase();
    if TRAVEL_SUBJECT.is_match(&lower) {
        return Some("travel");
    }
    // A cancelled meeting is not an order: only statuses that only orders have.
    let status = order_status(subject, "");
    if matches!(
        status,
        "ordered" | "shipped" | "out_for_delivery" | "delivered" | "refunded"
    ) || RECEIPT_SUBJECT.is_match(&lower)
    {
        return Some("order");
    }
    if STATEMENT_SUBJECT.is_match(&lower) {
        return Some("finance");
    }
    None
}

fn merchant(from_name: &str, from_email: &str) -> String {
    let name = from_name.trim().trim_matches('"').trim();
    if !name.is_empty() && !name.contains('@') {
        return name.to_owned();
    }
    let domain = from_email.rsplit_once('@').map(|(_, d)| d).unwrap_or("");
    let parts: Vec<&str> = domain.split('.').collect();
    let base = match parts.len() {
        0 | 1 => domain,
        n if parts[n - 2].len() <= 3 && n >= 3 => parts[n - 3],
        n => parts[n - 2],
    };
    let mut chars = base.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What one message says about its order.
pub(super) fn order_of(account: &str, message: &super::store::Message, text: &str) -> Order {
    let all = format!("{}\n{}", message.subject, text);
    let order_no = ORDER_NO
        .captures_iter(&all)
        .map(|c| c[1].to_owned())
        .find(|n| n.chars().any(|c| c.is_ascii_digit()))
        .unwrap_or_default();
    let (carrier, tracking) = if let Some(m) = UPS.find(&all) {
        ("UPS".to_owned(), m.as_str().to_owned())
    } else if let Some(m) = USPS.find(&all) {
        ("USPS".to_owned(), m.as_str().to_owned())
    } else {
        let carrier = CARRIERS
            .iter()
            .find(|c| {
                Regex::new(&format!(r"\b{}\b", regex::escape(c))).is_ok_and(|r| r.is_match(&all))
            })
            .map(|c| (*c).to_owned())
            .unwrap_or_default();
        let tracking = TRACKING
            .captures(&all)
            .map(|c| c[1].to_owned())
            .filter(|t| t.chars().any(|c| c.is_ascii_digit()))
            .unwrap_or_default();
        (carrier, tracking)
    };
    let amount = TOTAL
        .captures(&all)
        .map(|c| c[1].to_owned())
        .or_else(|| AMOUNT.find(&all).map(|m| m.as_str().to_owned()))
        .unwrap_or_default();
    let arrived = arrived(message);
    let expected = EXPECTED
        .captures_iter(&all)
        .find_map(|c| dates(&c[1], arrived).into_iter().find(|d| *d >= arrived))
        .map(|d| d.to_string());
    Order {
        account: account.to_owned(),
        message_id: message.id.clone(),
        thread_id: message.thread_id.clone(),
        merchant: merchant(&message.from_name, &message.from_email),
        order_no,
        status: order_status(&message.subject, text).to_owned(),
        item: String::new(),
        carrier,
        tracking,
        amount,
        expected,
        date: message.date.clone(),
        subject: message.subject.clone(),
        business: None,
    }
}

/// The day a message arrived, else today.
fn arrived(message: &super::store::Message) -> NaiveDate {
    message
        .date
        .as_deref()
        .and_then(|d| DateTime::parse_from_rfc3339(d).ok())
        .map(|d| d.with_timezone(&chrono::Local).date_naive())
        .unwrap_or_else(|| chrono::Local::now().date_naive())
}

static HREF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)href\s*=\s*["'](https?://[^"'\s<>]+)["']"#).unwrap());
static BARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://[^\s<>()\[\]]+").unwrap());

/// The web links a newsletter holds, in order, without unsubscribe and preference links.
pub(super) fn links(html: &str, text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let all = HREF
        .captures_iter(html)
        .map(|c| c[1].to_owned())
        .chain(BARE.find_iter(text).map(|m| m.as_str().to_owned()));
    for link in all {
        let link = link.replace("&amp;", "&");
        let lower = link.to_lowercase();
        if any(
            &lower,
            &[
                "unsubscribe",
                "preferences",
                "optout",
                "opt-out",
                "manage-subscription",
                "view-in-browser",
                "/open?",
                "pixel",
            ],
        ) {
            continue;
        }
        if !found.contains(&link) {
            found.push(link);
        }
        if found.len() == LINKS {
            break;
        }
    }
    found
}

fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((at, _)) => text[..at].to_owned(),
        None => text.to_owned(),
    }
}

/// The text and markup of one message, read from the mailbox.
pub(super) async fn read(account: &str, id: &str) -> Result<(String, String), &'static str> {
    let full = crate::providers::m365::call(
        "m365.read",
        &json!({"accountId": account, "id": id, "full": true}),
    )
    .await?;
    let prepared = crate::message::content::prepare(&full, Utc::now().timestamp_millis())?;
    Ok((
        prepared["body"]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        prepared["html"].as_str().unwrap_or_default().to_owned(),
    ))
}

/// Keeps what a filed kind needs of each message just decided. A message that cannot be read
/// keeps what its headers say (an order from its subject, a trip ending on the default day).
pub(super) async fn capture(account: String, thread: String, decision: String, ids: Vec<String>) {
    for id in ids {
        let Ok(Some(message)) = Store::open().and_then(|s| s.message(&account, &id)) else {
            continue;
        };
        let (text, html) = read(&account, &id).await.unwrap_or_default();
        let Ok(store) = Store::open() else { return };
        let _ = match decision.as_str() {
            "digest" => store.put_digest_item(&DigestItem {
                account: account.clone(),
                message_id: id.clone(),
                thread_id: thread.clone(),
                from_email: message.from_email.clone(),
                from_name: message.from_name.clone(),
                subject: message.subject.clone(),
                date: message.date.clone(),
                links: links(&html, &text),
                text: clip(
                    if text.is_empty() {
                        &message.snippet
                    } else {
                        &text
                    },
                    TEXT_LIMIT,
                ),
            }),
            "order" => store.put_order(&order_of(&account, &message, &text)),
            "travel" => {
                let day = arrived(&message);
                let all = format!("{}\n{}", message.subject, text);
                match trip_end(&all, day) {
                    Some(end) => {
                        store.put_trip(&account, &thread, &end.to_string(), true, &message.subject)
                    }
                    None => store.put_trip(
                        &account,
                        &thread,
                        &(day + Duration::days(TRIP_DEFAULT_DAYS)).to_string(),
                        false,
                        &message.subject,
                    ),
                }
            }
            _ => Ok(()),
        };
    }
}

/// The Orders & Receipts view: messages grouped into orders (by merchant and order number, else
/// by conversation), each with its latest status.
pub(super) fn grouped(orders: &[Order]) -> Vec<Value> {
    let mut groups: Vec<(String, Vec<&Order>)> = Vec::new();
    for order in orders {
        let key = if order.order_no.is_empty() {
            format!("{}\n{}", order.account, order.thread_id)
        } else {
            format!("{}\n{}", order.merchant.to_lowercase(), order.order_no)
        };
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(order),
            None => groups.push((key, vec![order])),
        }
    }
    let mut list: Vec<Value> = groups
        .into_iter()
        .map(|(_, messages)| {
            let latest = messages[messages.len() - 1];
            let pick = |f: fn(&Order) -> &str| {
                messages
                    .iter()
                    .rev()
                    .map(|o| f(o))
                    .find(|v| !v.is_empty())
                    .unwrap_or_default()
                    .to_owned()
            };
            // A receipt says nothing about where an order is: the latest status that does wins.
            let status = messages
                .iter()
                .rev()
                .map(|o| o.status.as_str())
                .find(|s| *s != "receipt")
                .unwrap_or("receipt");
            json!({
                "accountId": latest.account,
                "threadId": latest.thread_id,
                "messageIds": messages.iter().map(|o| o.message_id.as_str()).collect::<Vec<_>>(),
                "merchant": latest.merchant,
                "orderNo": pick(|o| &o.order_no),
                "status": status,
                "carrier": pick(|o| &o.carrier),
                "tracking": pick(|o| &o.tracking),
                "amount": pick(|o| &o.amount),
                "expected": messages.iter().rev().find_map(|o| o.expected.clone()),
                "date": latest.date,
                "first": messages[0].date,
                "subject": latest.subject,
                "business": messages.iter().find_map(|o| o.business),
            })
        })
        .collect();
    list.sort_by(|a, b| b["date"].as_str().cmp(&a["date"].as_str()));
    list
}

const INVALID: &str = "invalid_params";
const ORDER_DAYS: i64 = 120;

/// `orders {days?}`: the Orders & Receipts view, `{orders: [...]}` newest first (see `grouped`).
pub(super) fn orders(params: &Value) -> Result<Value, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map.keys().any(|k| k != "days") {
        return Err(INVALID);
    }
    let days = match map.get("days") {
        None | Some(Value::Null) => ORDER_DAYS,
        Some(v) => v
            .as_i64()
            .filter(|d| (1..=730).contains(d))
            .ok_or(INVALID)?,
    };
    let since =
        (Utc::now() - Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    Ok(json!({"orders": grouped(&Store::open()?.orders(&since)?)}))
}

/// `business {accountId, messageIds, business}`: marks an order's receipts as business (`true`),
/// personal (`false`) or unmarked (`null`).
pub(super) fn business(params: &Value) -> Result<Value, &'static str> {
    let map = params.as_object().ok_or(INVALID)?;
    if map
        .keys()
        .any(|k| !matches!(k.as_str(), "accountId" | "messageIds" | "business"))
    {
        return Err(INVALID);
    }
    let account = map
        .get("accountId")
        .and_then(Value::as_str)
        .ok_or(INVALID)?;
    let ids: Vec<String> = map
        .get("messageIds")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty() && l.len() <= 200)
        .ok_or(INVALID)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or(INVALID))
        .collect::<Result<_, _>>()?;
    let business = match map.get("business") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::Null) => None,
        _ => return Err(INVALID),
    };
    Store::open()?.set_business(account, &ids, business)?;
    Ok(json!({"business": business}))
}

/// `trips {}`: trips whose mail is waiting in the Inbox, soonest end first.
pub(super) fn trips(params: &Value) -> Result<Value, &'static str> {
    if !params.as_object().is_some_and(serde_json::Map::is_empty) {
        return Err(INVALID);
    }
    let trips: Vec<Value> = Store::open()?
        .trips()?
        .into_iter()
        .map(|(account, thread, ends_on, dated, subject)| {
            json!({"accountId": account, "threadId": thread, "endsOn": ends_on, "dated": dated, "subject": subject})
        })
        .collect();
    Ok(json!({"trips": trips}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triage::store::Message;

    #[test]
    fn exceptions_are_problems_with_trips_deliveries_and_payments_only() {
        assert_eq!(
            exception("Your flight BA123 has been cancelled", ""),
            Some("Travel cancelled")
        );
        assert_eq!(
            exception("Schedule change to your booking", ""),
            Some("Travel changed")
        );
        assert_eq!(exception("Gate change: now B32", ""), Some("Gate change"));
        assert_eq!(
            exception("We missed you", "Your parcel delivery attempt"),
            Some("Delivery problem")
        );
        assert_eq!(
            exception("Action needed", "Your payment was declined"),
            Some("Payment problem")
        );
        assert_eq!(exception("Canceled: Weekly sync", ""), None);
        assert_eq!(exception("Your order has shipped", ""), None);
        assert_eq!(exception("Your refund is on its way", ""), None);
        assert_eq!(exception("Advance refund issued for your item", ""), None);
        assert_eq!(
            exception("We were unable to process your refund", ""),
            Some("Refund problem")
        );
    }

    #[test]
    fn a_subject_that_plainly_names_an_order_a_trip_or_a_statement_gives_its_kind() {
        for (subject, kind) in [
            (
                "Your Amazon.com order of USB-C dock has shipped",
                Some("order"),
            ),
            ("Delivered: Your package", Some("order")),
            ("Your receipt from Uber", Some("order")),
            ("Thanks for your order #4411", Some("order")),
            (
                "[EXTERNAL]Ordered: 4 \"Polymaker Panchroma Matte...\"",
                Some("order"),
            ),
            ("Your Amazon.com order of Widget", Some("order")),
            ("Item cancelled successfully: \"Photo box\"", Some("order")),
            ("Check in for your flight to Seattle", Some("travel")),
            ("Your itinerary for DL 1234", Some("travel")),
            ("Your November statement is ready", Some("finance")),
            ("Canceled: Weekly sync", None),
            ("Your weekly digest", None),
            ("50% off everything this weekend", None),
        ] {
            assert_eq!(kind_hint(subject), kind, "{subject}");
        }
    }

    #[test]
    fn a_trip_ends_on_its_latest_travel_date_from_the_day_it_was_booked() {
        let booked = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let text = "Outbound Fri 12 Dec, return flight Dec 19th. Free cancellation until 10 December. © 2026";
        assert_eq!(
            trip_end(text, booked),
            NaiveDate::from_ymd_opt(2026, 12, 19)
        );
        // A year-less date before the booking is next year's.
        let text = "Check-in 3 Jan, check-out 2027-01-05";
        assert_eq!(trip_end(text, booked), NaiveDate::from_ymd_opt(2027, 1, 5));
        assert_eq!(trip_end("Thanks for travelling with us", booked), None);
        assert!(dates("marketing 12 times", booked).is_empty());
    }

    #[test]
    fn an_order_message_gives_its_merchant_number_status_tracking_and_amount() {
        let message = Message {
            id: "m1".into(),
            thread_id: "t1".into(),
            date: Some("2026-12-01T10:00:00Z".into()),
            from_email: "ship-confirm@amazon.co.uk".into(),
            from_name: String::new(),
            subject: "Your Amazon order #203-1234567-7654321 has shipped".into(),
            ..Message::default()
        };
        let text =
            "Arriving Tuesday, 9 December\nCarrier: UPS 1Z999AA10123456784\nOrder total: £24.10";
        let order = order_of("a", &message, text);
        assert_eq!(order.merchant, "Amazon");
        assert_eq!(order.order_no, "203-1234567-7654321");
        assert_eq!(order.status, "shipped");
        assert_eq!(
            (order.carrier.as_str(), order.tracking.as_str()),
            ("UPS", "1Z999AA10123456784")
        );
        assert_eq!(order.amount, "£24.10");
        assert_eq!(order.expected.as_deref(), Some("2026-12-09"));
        assert_eq!(order_status("Delivered: your package", ""), "delivered");
        assert_eq!(
            order_status("Your package will be delivered today", ""),
            "receipt"
        );
        assert_eq!(order_status("Out for delivery", ""), "out_for_delivery");
        assert_eq!(order_status("Thanks for your order", ""), "ordered");
        assert_eq!(order_status("Your receipt from Uber", ""), "receipt");
        assert_eq!(merchant("\"B&H Photo\"", "x@bhphoto.com"), "B&H Photo");
        assert_eq!(merchant("", "noreply@shop.example.com"), "Example");
    }

    #[test]
    fn the_messages_of_one_order_are_one_line_with_its_latest_status() {
        let order = |id: &str, status: &str, date: &str| Order {
            account: "a".into(),
            message_id: id.into(),
            thread_id: id.into(),
            merchant: "Shop".into(),
            order_no: "A12345".into(),
            status: status.into(),
            date: Some(date.into()),
            ..Order::default()
        };
        let mut shipped = order("2", "shipped", "2026-12-02");
        shipped.tracking = "1Z999AA10123456784".into();
        let list = grouped(&[
            order("1", "ordered", "2026-12-01"),
            shipped,
            order("3", "receipt", "2026-12-03"),
        ]);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["status"], "shipped");
        assert_eq!(list[0]["tracking"], "1Z999AA10123456784");
        assert_eq!(list[0]["messageIds"], json!(["1", "2", "3"]));
    }

    #[test]
    fn newsletter_links_leave_out_unsubscribe_and_repeat_links() {
        let html = r#"<a href="https://news.example/a?x=1&amp;y=2">A</a> <a href='https://news.example/unsubscribe'>U</a> <a href="https://news.example/a?x=1&y=2">again</a>"#;
        assert_eq!(
            links(html, "see https://other.example/b"),
            ["https://news.example/a?x=1&y=2", "https://other.example/b"]
        );
    }
}
