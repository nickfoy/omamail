//! Triage (this fork's own, see docs/TRIAGE.md): the local store and the `triage.*` methods over it.
//! Kept in its own directory so the fork stays easy to rebase on upstream.

mod auto;
mod brief;
mod classify;
mod digest;
mod followups;
mod history;
mod kinds;
mod learn;
mod ledger;
mod queue;
mod runner;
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
        "triage.run" => Box::pin(runner::run(params)).await,
        "triage.automation" => auto::automation(params),
        "triage.setAutomation" => auto::set_automation(params),
        "triage.automated" => auto::automated(params),
        "triage.digestPending" => digest::pending(params),
        "triage.digestSave" => digest::save(params),
        "triage.digests" => digest::list(params),
        "triage.digestOpened" => digest::opened(params),
        "triage.digestVote" => digest::vote(params),
        "triage.orders" => kinds::orders(params),
        "triage.business" => kinds::business(params),
        "triage.trips" => kinds::trips(params),
        "triage.rebands" => queue::rebands(params),
        "triage.classifier" => Box::pin(classify::classifier(params)).await,
        "triage.setClassifierKey" => Box::pin(classify::set_key(params)).await,
        "triage.clearClassifierKey" => Box::pin(classify::clear_key(params)).await,
        "triage.classifierReread" => classify::reread(params),
        "triage.followUps" => Box::pin(followups::follow_ups(params)).await,
        "triage.followUpSet" => Box::pin(followups::set(params)).await,
        "triage.commitments" => Box::pin(ledger::commitments(params)).await,
        "triage.commitmentSet" => Box::pin(ledger::set(params)).await,
        "triage.draftCommitment" => Box::pin(ledger::draft(params)).await,
        "triage.brief" => Box::pin(brief::brief(params)).await,
        "triage.briefsAhead" => Box::pin(brief::ahead(params)).await,
        _ => Err("method_not_found"),
    }
}
