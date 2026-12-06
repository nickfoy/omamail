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

#[tokio::test]
async fn a_category_is_recoloured_or_removed_by_name_and_an_unknown_name_is_missing() {
    isolated!();
    let world = World::new().await;
    world.fake.state().categories = vec![
        ("Travel".into(), "preset17".into()),
        ("FYI".into(), "preset18".into()),
        ("Reply".into(), "none".into()),
    ];
    let recolor = json!({"categories": [
        {"name": "travel", "color": "preset5"},
        {"name": "Owe", "color": "preset7"},
    ]});
    assert_eq!(
        world.call("m365.recolorCategories", recolor).await.unwrap(),
        json!({"changed": ["travel"], "missing": ["Owe"], "failed": [], "error": null})
    );
    let remove = json!({"names": ["FYI", "Reply", "FYI", "Finance"]});
    assert_eq!(
        world.call("m365.removeCategories", remove).await.unwrap(),
        json!({"changed": ["FYI", "Reply"], "missing": ["Finance"], "failed": [], "error": null})
    );
    assert_eq!(
        world.fake.state().categories,
        vec![("Travel".to_owned(), "preset5".to_owned())]
    );
    for asked in [
        json!({"names": []}),
        json!({"names": ["A\nB"]}),
        json!({"categories": [{"name": "Travel"}]}),
    ] {
        let method = if asked.get("names").is_some() {
            "m365.removeCategories"
        } else {
            "m365.recolorCategories"
        };
        assert_eq!(world.call(method, asked).await, Err("invalid_params"));
    }
}
