//! The mailbox's Outlook category list: `m365.categories` and `m365.addCategories`.

use serde_json::json;

use super::{World, isolated};

#[tokio::test]
async fn missing_categories_are_added_and_a_persons_own_are_never_changed() {
    isolated!();
    let world = World::new().await;
    world.fake.state().categories = vec![
        ("act".into(), "preset7".into()),
        ("Client Call".into(), "preset4".into()),
    ];
    let asked = json!({"categories": [
        {"name": "Act", "color": "preset0"},
        {"name": "Watch", "color": "preset3"},
        {"name": "WATCH", "color": "preset9"},
        {"name": "Owe"},
    ]});
    assert_eq!(
        world.call("m365.addCategories", asked).await.unwrap(),
        json!({"added": ["Watch", "Owe"], "kept": ["Act"], "failed": [], "error": null})
    );
    // `act` kept its own colour; nothing was removed; one POST per name added.
    assert_eq!(
        world.call("m365.categories", json!({})).await.unwrap(),
        json!({"categories": [
            {"name": "act", "color": "preset7"},
            {"name": "Client Call", "color": "preset4"},
            {"name": "Watch", "color": "preset3"},
            {"name": "Owe", "color": "none"},
        ]})
    );
    let posts = world
        .fake
        .graph()
        .iter()
        .filter(|r| r.method == "POST")
        .count();
    assert_eq!(posts, 2);
    // A second run changes nothing.
    let again = json!({"categories": [{"name": "Watch", "color": "preset3"}]});
    assert_eq!(
        world.call("m365.addCategories", again).await.unwrap()["kept"],
        json!(["Watch"])
    );
}

#[tokio::test]
async fn a_category_graph_cannot_take_is_refused_before_any_request() {
    isolated!();
    let world = World::new().await;
    for asked in [
        json!({}),
        json!({"categories": []}),
        json!({"categories": [{"name": " "}]}),
        json!({"categories": [{"name": "Act", "color": "red"}]}),
        json!({"categories": [{"name": "Act", "colour": "preset0"}]}),
        json!({"categories": "Act"}),
    ] {
        assert_eq!(
            world.call("m365.addCategories", asked.clone()).await,
            Err("invalid_params"),
            "{asked}"
        );
    }
    assert!(world.fake.graph().is_empty());
}
