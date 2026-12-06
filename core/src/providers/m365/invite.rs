//! Meeting invitations in the mailbox, answered through Outlook's own calendar.
//!
//! - `invitation {accountId, messageId}` reads the event a meeting request carries, with what else
//!   is in the calendar at that time: `{invitation: null}` for a message that is not a meeting
//!   request, else `{invitation: {subject, start, end, allDay, location, organizer, response,
//!   cancelled, clashes: [{subject, start, end}]}}`. Times are UTC, RFC 3339. A clash is an event
//!   of the calendar that overlaps it and is not free time; the invitation's own event is not one.
//! - `respond {accountId, messageId, response}` answers the event as `accept`, `tentative` or
//!   `decline`, and sends the organiser the answer (Outlook's own response, not a mail this app
//!   writes). It answers `{response}`. A person's press is what asks for it; nothing calls it alone.

use reqwest::Method;
use serde_json::{Value, json};

use super::graph::{Graph, Mode, url};
use super::{ids, params};

const INVALID: &str = "invalid_params";
const NOT_AN_INVITATION: &str = "m365_not_an_invitation";
/// More than a day's calendar ever holds; the clash list stops there.
const CLASHES: &str = "50";

/// A Graph `dateTimeTimeZone` asked for in UTC, as RFC 3339.
fn utc(value: &Value) -> Option<String> {
    let at = value["dateTime"].as_str()?;
    let at = at.split('.').next().unwrap_or(at);
    chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .map(|t| {
            t.and_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
}

/// The event a meeting request carries, or `None` for any other message.
async fn event(graph: &Graph, message: &str) -> Result<Option<Value>, &'static str> {
    let endpoint = url(
        &["me", "messages", message],
        &[
            ("$select", "id,meetingMessageType"),
            (
                "$expand",
                "microsoft.graph.eventMessage/event($select=id,subject,start,end,isAllDay,location,organizer,responseStatus,isCancelled)",
            ),
        ],
    )?;
    let body = graph.get(&endpoint).await.map_err(|fault| fault.code)?;
    Ok(body
        .get("event")
        .filter(|event| event["id"].as_str().is_some_and(|id| !id.is_empty()))
        .cloned())
}

/// Graph's answer word for a person's response.
fn graph_response(value: &str) -> &'static str {
    match value {
        "accepted" | "organizer" => "accept",
        "tentativelyAccepted" => "tentative",
        "declined" => "decline",
        _ => "none",
    }
}

pub(super) async fn invitation(request: &Value) -> Result<Value, &'static str> {
    let map = params::object(request, &["accountId", "messageId"])?;
    let account = params::account(map)?;
    let message = ids::decode(params::message_id(map, "messageId")?)?;
    let graph = Graph::read_only(account);
    let Some(event) = event(&graph, &message).await? else {
        return Ok(json!({"invitation": null}));
    };
    let (start, end) = (utc(&event["start"]), utc(&event["end"]));
    let mut clashes = Vec::new();
    if let (Some(start), Some(end)) = (&start, &end) {
        let view = url(
            &["me", "calendarView"],
            &[
                ("startDateTime", start),
                ("endDateTime", end),
                ("$select", "id,subject,start,end,showAs,isCancelled"),
                ("$top", CLASHES),
            ],
        )?;
        let found = graph.get(&view).await.map_err(|fault| fault.code)?;
        for other in found["value"].as_array().into_iter().flatten() {
            let own = other["id"] == event["id"];
            let free = matches!(other["showAs"].as_str(), Some("free"));
            if own || free || other["isCancelled"] == true {
                continue;
            }
            clashes.push(json!({
                "subject": other["subject"].as_str().unwrap_or_default(),
                "start": utc(&other["start"]),
                "end": utc(&other["end"]),
            }));
        }
    }
    let organizer = &event["organizer"]["emailAddress"];
    Ok(json!({"invitation": {
        "subject": event["subject"].as_str().unwrap_or_default(),
        "start": start,
        "end": end,
        "allDay": event["isAllDay"] == true,
        "location": event["location"]["displayName"].as_str().unwrap_or_default(),
        "organizer": {
            "name": organizer["name"].as_str().unwrap_or_default(),
            "email": organizer["address"].as_str().unwrap_or_default(),
        },
        "response": graph_response(event["responseStatus"]["response"].as_str().unwrap_or_default()),
        "cancelled": event["isCancelled"] == true,
        "clashes": clashes,
    }}))
}

pub(super) async fn respond(request: &Value) -> Result<Value, &'static str> {
    let map = params::object(request, &["accountId", "messageId", "response"])?;
    let account = params::account(map)?;
    let message = ids::decode(params::message_id(map, "messageId")?)?;
    let response = params::text(map, "response")?;
    let action = match response {
        "accept" => "accept",
        "tentative" => "tentativelyAccept",
        "decline" => "decline",
        _ => return Err(INVALID),
    };
    let graph = Graph::new(account);
    let event = event(&graph, &message).await?.ok_or(NOT_AN_INVITATION)?;
    let id = event["id"].as_str().ok_or(NOT_AN_INVITATION)?;
    let endpoint = url(&["me", "events", id, action], &[])?;
    let body = json!({"sendResponse": true}).to_string();
    graph
        .request(
            Mode::Once,
            Method::POST,
            &endpoint,
            Some(("application/json", body.as_bytes())),
            0,
        )
        .await
        .map_err(|fault| fault.code)?;
    Ok(json!({"response": response}))
}
