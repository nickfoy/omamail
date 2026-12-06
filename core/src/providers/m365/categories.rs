//! The mailbox's Outlook category list (its "master categories"): `m365.categories` and
//! `m365.addCategories`. A message's own categories are set with `m365.modify`; this is the list
//! that gives the names their colours in every Outlook.
//!
//! - `categories {accountId}` answers `{categories: [{name, color}]}`, in Graph's order. A colour is
//!   Graph's preset name (`preset0` to `preset24`) or `none`.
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

async fn list(graph: &Graph) -> Result<Vec<(String, String)>, &'static str> {
    let url = url(&["me", "outlook", "masterCategories"], &[])?;
    let body = graph.get(&url).await.map_err(|fault| fault.code)?;
    let rows = body["value"]
        .as_array()
        .filter(|rows| rows.len() <= LIST_MAX)
        .ok_or("m365_invalid_response")?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let name = row["displayName"].as_str().filter(|n| name(n))?;
            let color = row["color"].as_str().filter(|c| color(c)).unwrap_or("none");
            Some((name.to_owned(), color.to_owned()))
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
        .map(|(name, color)| json!({"name": name, "color": color}))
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
            .any(|(n, _)| n.to_lowercase() == wanted.to_lowercase())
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
