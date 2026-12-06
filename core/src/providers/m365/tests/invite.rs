//! Meeting invitations: `m365.invitation` and `m365.respond`.

use serde_json::json;

use super::{Resp, World, gid, isolated, oid};

fn event() -> serde_json::Value {
    json!({
        "id": "EV1",
        "subject": "Quarterly review",
        "start": {"dateTime": "2099-01-09T15:00:00.0000000", "timeZone": "UTC"},
        "end": {"dateTime": "2099-01-09T16:00:00.0000000", "timeZone": "UTC"},
        "isAllDay": false,
        "location": {"displayName": "Room 4"},
        "organizer": {"emailAddress": {"name": "Ann", "address": "ann@example.org"}},
        "responseStatus": {"response": "notResponded"},
        "isCancelled": false,
    })
}

#[tokio::test]
async fn an_invitation_is_read_with_what_clashes_and_answered_through_the_calendar() {
    isolated!();
    let world = World::new().await;
    let invite = format!("/v1.0/me/messages/{}", gid(1));
    let plain = format!("/v1.0/me/messages/{}", gid(2));
    world.fake.hook(move |req| {
        if req.path == invite && req.method == "GET" {
            return Some(Resp::json(
                200,
                json!({"id": "x", "meetingMessageType": "meetingRequest", "event": event()}),
            ));
        }
        if req.path == plain {
            return Some(Resp::json(200, json!({"id": "y"})));
        }
        if req.path == "/v1.0/me/calendarView" {
            return Some(Resp::json(
                200,
                json!({"value": [
                    event(),
                    {"id": "EV2", "subject": "Standup", "showAs": "busy", "isCancelled": false,
                     "start": {"dateTime": "2099-01-09T15:30:00.0000000", "timeZone": "UTC"},
                     "end": {"dateTime": "2099-01-09T15:45:00.0000000", "timeZone": "UTC"}},
                    {"id": "EV3", "subject": "Lunch hold", "showAs": "free", "isCancelled": false,
                     "start": {"dateTime": "2099-01-09T15:00:00", "timeZone": "UTC"},
                     "end": {"dateTime": "2099-01-09T16:00:00", "timeZone": "UTC"}},
                ]}),
            ));
        }
        if req.path == "/v1.0/me/events/EV1/tentativelyAccept" {
            return Some(Resp::status(202));
        }
        None
    });
    let found = world
        .call("m365.invitation", json!({"messageId": oid(1)}))
        .await
        .unwrap();
    assert_eq!(
        found["invitation"],
        json!({
            "subject": "Quarterly review",
            "start": "2099-01-09T15:00:00Z", "end": "2099-01-09T16:00:00Z", "allDay": false,
            "location": "Room 4",
            "organizer": {"name": "Ann", "email": "ann@example.org"},
            "response": "none", "cancelled": false,
            "clashes": [{"subject": "Standup", "start": "2099-01-09T15:30:00Z", "end": "2099-01-09T15:45:00Z"}],
        })
    );
    assert_eq!(
        world
            .call("m365.invitation", json!({"messageId": oid(2)}))
            .await
            .unwrap(),
        json!({"invitation": null})
    );
    assert_eq!(
        world
            .call(
                "m365.respond",
                json!({"messageId": oid(1), "response": "tentative"})
            )
            .await
            .unwrap(),
        json!({"response": "tentative"})
    );
    let answered = world
        .fake
        .graph()
        .into_iter()
        .find(|r| r.method == "POST")
        .unwrap();
    assert_eq!(answered.path, "/v1.0/me/events/EV1/tentativelyAccept");
    assert_eq!(answered.json(), json!({"sendResponse": true}));
    assert_eq!(
        world
            .call(
                "m365.respond",
                json!({"messageId": oid(2), "response": "accept"})
            )
            .await,
        Err("m365_not_an_invitation")
    );
    assert_eq!(
        world
            .call(
                "m365.respond",
                json!({"messageId": oid(1), "response": "maybe"})
            )
            .await,
        Err("invalid_params")
    );
}
