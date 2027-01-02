//! Tests for the results a stopped run gives to the tool calls it left open (#352).

use serde_json::{Value, json};

use super::tests::test_database_path;
use super::tool_approvals::{NewToolApproval, ToolApprovalDecision};
use super::tool_tests::started_run;
use super::tools::{
    NewToolInvocation, NewToolResult, StoredToolInvocation, ToolAuditOutcome, ToolAuditPolicy,
};
use super::*;

/// Records one call that has no result yet.
fn open_call(store: &ConversationStore, run_id: &str, call_id: &str, policy: ToolAuditPolicy) {
    store
        .checkpoint_tool_invocation(NewToolInvocation {
            provider_run_id: run_id.into(),
            provider_call_id: call_id.into(),
            tool_name: call_id.into(),
            arguments: json!({}),
            audit_policy: policy,
        })
        .expect("call should append");
}

/// Records the user's decision about one call.
fn decide(store: &ConversationStore, run_id: &str, call_id: &str, decision: ToolApprovalDecision) {
    store
        .checkpoint_tool_approval(NewToolApproval {
            provider_run_id: run_id.into(),
            provider_call_id: call_id.into(),
            decision,
        })
        .expect("decision should append");
}

/// Builds the successful result of one call.
fn success(run_id: &str, call_id: &str) -> NewToolResult {
    NewToolResult {
        provider_run_id: run_id.into(),
        provider_call_id: call_id.into(),
        output: json!({"ok": true}),
        is_error: false,
        audit_outcome: ToolAuditOutcome::Success,
        duration_ms: 7,
    }
}

/// Loads the tool calls of the conversation's only reply.
fn calls(store: &ConversationStore, conversation_id: &str) -> Vec<StoredToolInvocation> {
    store
        .load_conversation(conversation_id)
        .expect("conversation should load")
        .messages[1]
        .provider_run
        .clone()
        .expect("reply should keep its run")
        .tool_invocations
}

#[test]
fn a_stopped_run_gives_every_open_call_a_result() {
    let store = ConversationStore::initialize(test_database_path()).unwrap();
    let (conversation, run_id) = started_run(&store);
    open_call(&store, &run_id, "finished", ToolAuditPolicy::Safe);
    store
        .checkpoint_tool_result(success(&run_id, "finished"))
        .unwrap();
    open_call(&store, &run_id, "fetching", ToolAuditPolicy::Safe);
    open_call(
        &store,
        &run_id,
        "undecided",
        ToolAuditPolicy::ApprovalRequired,
    );
    open_call(
        &store,
        &run_id,
        "approved",
        ToolAuditPolicy::ApprovalRequired,
    );
    decide(&store, &run_id, "approved", ToolApprovalDecision::Approved);
    open_call(&store, &run_id, "denied", ToolAuditPolicy::ApprovalRequired);
    decide(&store, &run_id, "denied", ToolApprovalDecision::Denied);

    store
        .finish_provider_run(&run_id, ProviderRunState::Cancelled, None, None)
        .unwrap();

    let calls = calls(&store, &conversation.id);
    let results: Vec<(&str, Value, Option<ToolAuditOutcome>, Option<u64>)> = calls
        .iter()
        .map(|call| {
            let result = call.result.as_ref().expect("no call may stay open");
            assert_eq!(result.is_error, call.tool_name != "finished");
            (
                call.tool_name.as_str(),
                result.output.clone(),
                call.audit.outcome,
                call.audit.duration_ms,
            )
        })
        .collect();
    let failed = Some(ToolAuditOutcome::ExecutionFailed);
    assert_eq!(
        results,
        [
            (
                "finished",
                json!({"ok": true}),
                Some(ToolAuditOutcome::Success),
                Some(7)
            ),
            (
                "fetching",
                json!({"ok": false, "error": {
                    "code": "execution_failed",
                    "message": "The reply was stopped before this tool finished.",
                }}),
                failed,
                None
            ),
            ("undecided", json!({"status": "cancelled"}), failed, None),
            ("approved", json!({"status": "cancelled"}), failed, None),
            (
                "denied",
                json!({"status": "denied"}),
                Some(ToolAuditOutcome::ApprovalRequired),
                None
            ),
        ]
    );
}

#[test]
fn a_tool_that_outlives_the_stop_cannot_change_its_result() {
    let store = ConversationStore::initialize(test_database_path()).unwrap();
    let (conversation, run_id) = started_run(&store);
    open_call(&store, &run_id, "fetching", ToolAuditPolicy::Safe);
    store
        .finish_provider_run(&run_id, ProviderRunState::Cancelled, None, None)
        .unwrap();

    // Web and mail tools run on a blocking thread that Stop does not end; this is their late result.
    assert!(
        store
            .checkpoint_tool_result(success(&run_id, "fetching"))
            .is_err()
    );

    assert_eq!(
        calls(&store, &conversation.id)[0].audit.outcome,
        Some(ToolAuditOutcome::ExecutionFailed)
    );
}

#[test]
fn a_failed_run_does_not_claim_that_its_open_call_was_stopped() {
    let store = ConversationStore::initialize(test_database_path()).unwrap();
    let (conversation, run_id) = started_run(&store);
    open_call(&store, &run_id, "fetching", ToolAuditPolicy::Safe);
    store
        .finish_provider_run(&run_id, ProviderRunState::Failed, Some("internal"), None)
        .unwrap();

    assert!(calls(&store, &conversation.id)[0].result.is_none());
}
