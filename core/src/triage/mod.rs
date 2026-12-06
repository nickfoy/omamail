//! Triage (this fork's own, see docs/TRIAGE.md): the local store and the `triage.*` methods over it.
//! Kept in its own directory so the fork stays easy to rebase on upstream.

mod history;
mod learn;
mod queue;
pub(crate) mod store;

use serde_json::Value;

/// Dispatches every `triage.*` method.
pub async fn call(method: &str, params: &Value) -> Result<Value, &'static str> {
    match method {
        "triage.history" => Box::pin(history::history(params)).await,
        "triage.historyStatus" => history::status(params),
        "triage.queue" => Box::pin(queue::queue(params)).await,
        "triage.decide" => Box::pin(queue::decide(params)).await,
        "triage.undo" => Box::pin(queue::undo(params)).await,
        "triage.conversation" => queue::conversation(params),
        "triage.rule" => queue::rule(params),
        "triage.rules" => queue::rules(params),
        "triage.client" => queue::client(params),
        "triage.clients" => queue::clients(params),
        "triage.clientSuggestions" => queue::client_suggestions(params),
        "triage.replied" => Box::pin(queue::replied(params)).await,
        _ => Err("method_not_found"),
    }
}
