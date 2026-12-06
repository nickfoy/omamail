//! The mailbox's Outlook category list (its "master categories"): `m365.categories` and
//! `m365.addCategories`. A message's own categories are set with `m365.modify`; this is the list
//! that gives the names their colours in every Outlook.
//!
//! - `categories {accountId}` answers `{categories: [{name, color}]}`, in Graph's order. A colour is
//!   Graph's preset name (`preset0` to `preset24`) or `none`.
//! - `recolorCategories {accountId, categories: [{name, color}]}` gives names the list has a new
//!   colour, and `removeCategories {accountId, names: [name]}` deletes names from the list. Both
//!   answer `{changed, missing, failed, error}` by name, in the order asked; a name the list does not
//!   have is `missing`, not failed. Removing a name from the list leaves the messages that carry it
//!   as they are (Outlook then shows it without a colour).
//! - `addCategories {accountId, categories: [{name, color}]}` adds each name the list does not have
//!   yet (names are compared case-insensitively, as Outlook does) and never changes or removes one it
//!   has: a person's own colour stays. It answers `{added, kept, failed, error}` by name, in the
//!   order asked. A name Graph says exists (`409`) is kept, not failed.

use reqwest::Method;
use serde_json::{Value, json};

use super::graph::{Graph, Mode, url};
use super::params;

const INVALID: &str = "invalid_params";
/// More than a person's list ever holds; a longer answer is not a list we read.
const LIST_MAX: usize = 1000;
const ADD_MAX: usize = 32;
const NAME_MAX: usize = 255;

fn color(text: &str) -> bool {
    let preset = |n: &str| {
        (n == "0" || (!n.starts_with('0') && n.len() <= 2))
            && n.bytes().all(|b| b.is_ascii_digit())
            && n.parse::<u8>().is_ok_and(|n| n <= 24)
    };
    text == "none" || text.strip_prefix("preset").is_some_and(preset)
}

fn name(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= NAME_MAX && !text.chars().any(char::is_control)
}

/// One entry of the list: Graph's id for it, its name and colour.
struct Row {
    id: String,
    name: String,
    color: String,
}

async fn list(graph: &Graph) -> Result<Vec<Row>, &'static str> {
    let url = url(&["me", "outlook", "masterCategories"], &[])?;
    let body = graph.get(&url).await.map_err(|fault| fault.code)?;
    let rows = body["value"]
        .as_array()
        .filter(|rows| rows.len() <= LIST_MAX)
        .ok_or("m365_invalid_response")?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let id = row["id"]
                .as_str()
                .filter(|id| (1..=256).contains(&id.len()))?;
            let name = row["displayName"].as_str().filter(|n| name(n))?;
            let color = row["color"].as_str().filter(|c| color(c)).unwrap_or("none");
            Some(Row {
                id: id.to_owned(),
                name: name.to_owned(),
                color: color.to_owned(),
            })
        })
        .collect())
}

/// `m365.categories {accountId}`.
pub(super) async fn categories(request: &Value) -> Result<Value, &'static str> {
    let map = params::object(request, &["accountId"])?;
    let graph = Graph::new(params::account(map)?);
    let rows = list(&graph).await?;
    let rows: Vec<_> = rows
        .into_iter()
        .map(|row| json!({"name": row.name, "color": row.color}))
        .collect();
    Ok(json!({"categories": rows}))
}

/// `m365.addCategories {accountId, categories: [{name, color}]}`.
pub(super) async fn add(request: &Value) -> Result<Value, &'static str> {
    let map = params::object(request, &["accountId", "categories"])?;
    let account = params::account(map)?;
    let asked = map
        .get("categories")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty() && list.len() <= ADD_MAX)
        .ok_or(INVALID)?;
    let mut wanted: Vec<(String, String)> = Vec::new();
    for entry in asked {
        let entry = params::object(entry, &["name", "color"])?;
        let name_ = params::text(entry, "name")?;
        let color_ = params::optional(entry, "color")?.unwrap_or("none");
        if !name(name_) || !color(color_) {
            return Err(INVALID);
        }
        if !wanted.iter().any(|(n, _)| n.eq_ignore_ascii_case(name_)) {
            wanted.push((name_.to_owned(), color_.to_owned()));
        }
    }
    let graph = Graph::new(account);
    let existing = list(&graph).await?;
    let has = |wanted: &str| {
        existing
            .iter()
            .any(|row| row.name.to_lowercase() == wanted.to_lowercase())
    };
    let endpoint = url(&["me", "outlook", "masterCategories"], &[])?;
    let (mut added, mut kept, mut failed, mut error) = (vec![], vec![], vec![], None);
    for (name_, color_) in wanted {
        if has(&name_) {
            kept.push(name_);
            continue;
        }
        let body = json!({"displayName": name_, "color": color_}).to_string();
        let reply = graph
            .request(
                Mode::Write,
                Method::POST,
                &endpoint,
                Some(("application/json", body.as_bytes())),
                0,
            )
            .await;
        match reply {
            // The 2xx is what says it was made; Graph's copy of the category is not read.
            Ok(_) => added.push(name_),
            Err(fault) if fault.status == 409 => kept.push(name_),
            Err(fault) => {
                error.get_or_insert(fault.code);
                failed.push(name_);
            }
        }
    }
    Ok(json!({"added": added, "kept": kept, "failed": failed, "error": error}))
}

/// What one request does to an entry the list has.
enum Change {
    Recolor(String),
    Remove,
}

/// `m365.recolorCategories {accountId, categories: [{name, color}]}`.
pub(super) async fn recolor(request: &Value) -> Result<Value, &'static str> {
    let map = params::object(request, &["accountId", "categories"])?;
    let mut asked = Vec::new();
    for entry in entries(map.get("categories"))? {
        let entry = params::object(entry, &["name", "color"])?;
        let (name_, color_) = (params::text(entry, "name")?, params::text(entry, "color")?);
        if !name(name_) || !color(color_) {
            return Err(INVALID);
        }
        asked.push((name_.to_owned(), Change::Recolor(color_.to_owned())));
    }
    change(params::account(map)?, asked).await
}

/// `m365.removeCategories {accountId, names: [name]}`.
pub(super) async fn remove(request: &Value) -> Result<Value, &'static str> {
    let map = params::object(request, &["accountId", "names"])?;
    let mut asked = Vec::new();
    for entry in entries(map.get("names"))? {
        let name_ = entry.as_str().filter(|n| name(n)).ok_or(INVALID)?;
        asked.push((name_.to_owned(), Change::Remove));
    }
    change(params::account(map)?, asked).await
}

fn entries(value: Option<&Value>) -> Result<&Vec<Value>, &'static str> {
    value
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty() && list.len() <= ADD_MAX)
        .ok_or(INVALID)
}

async fn change(account: &str, asked: Vec<(String, Change)>) -> Result<Value, &'static str> {
    let graph = Graph::new(account);
    let existing = list(&graph).await?;
    let (mut changed, mut missing, mut failed, mut error) = (vec![], vec![], vec![], None);
    let mut done: Vec<String> = Vec::new();
    for (name_, what) in asked {
        let lower = name_.to_lowercase();
        if done.contains(&lower) {
            continue;
        }
        done.push(lower.clone());
        let Some(row) = existing.iter().find(|row| row.name.to_lowercase() == lower) else {
            missing.push(name_);
            continue;
        };
        let endpoint = url(&["me", "outlook", "masterCategories", &row.id], &[])?;
        let reply = match what {
            Change::Recolor(color_) => {
                let body = json!({"color": color_}).to_string();
                graph
                    .request(
                        Mode::Write,
                        Method::PATCH,
                        &endpoint,
                        Some(("application/json", body.as_bytes())),
                        0,
                    )
                    .await
            }
            Change::Remove => {
                graph
                    .request(Mode::Write, Method::DELETE, &endpoint, None, 0)
                    .await
            }
        };
        match reply {
            Ok(_) => changed.push(name_),
            // Gone since the list was read: a removal is done, a recolour has nothing to change.
            Err(fault) if fault.status == 404 => missing.push(name_),
            Err(fault) => {
                error.get_or_insert(fault.code);
                failed.push(name_);
            }
        }
    }
    Ok(json!({"changed": changed, "missing": missing, "failed": failed, "error": error}))
}

#[cfg(test)]
mod tests {
    use super::{color, name};

    #[test]
    fn colours_are_graphs_presets_and_names_are_typed_text() {
        for good in ["none", "preset0", "preset24", "preset7"] {
            assert!(color(good), "{good}");
        }
        for bad in [
            "preset25", "preset", "preset+3", "preset-1", "preset07", "red", "Preset1", "",
        ] {
            assert!(!color(bad), "{bad}");
        }
        assert!(name("Act") && name("Waiting on them"));
        assert!(!name(" ") && !name("A\nB") && !name(&"x".repeat(256)));
    }
}
