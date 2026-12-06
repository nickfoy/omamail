//! Triage (this fork's own, see docs/TRIAGE.md): the local store and the `triage.*` methods over it.
//! Kept in its own directory so the fork stays easy to rebase on upstream.

mod history;
pub(crate) mod store;

use serde_json::Value;

/// Dispatches every `triage.*` method.
pub async fn call(method: &str, params: &Value) -> Result<Value, &'static str> {
    match method {
        "triage.history" => Box::pin(history::history(params)).await,
        "triage.historyStatus" => history::status(params),
        _ => Err("method_not_found"),
    }
}
