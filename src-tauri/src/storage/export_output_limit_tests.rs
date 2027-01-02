//! The conversation exports say when a reply was cut at the output-token limit (#359).

use super::export::{render_conversation_json, render_conversation_markdown};
use super::export_tests::export_message;
use super::*;

/// One conversation whose only message is a reply in `state`, cut at the output limit or not.
fn conversation_with_reply(state: MessageState, cut: bool) -> StoredConversation {
    let mut reply = export_message(StoredRole::Assistant, "An answer", None, state);
    reply.provider_run = Some(StoredProviderRun {
        id: "native-run-id".into(),
        state: ProviderRunState::Completed,
        reasoning_effort: StoredReasoningEffort::Off,
        started_at_ms: 1,
        completed_at_ms: Some(2),
        error_code: None,
        usage: None,
        output_limit_reached: cut,
        tool_invocations: Vec::new(),
    });
    StoredConversation {
        id: "conversation-id".into(),
        title: "Limit".into(),
        current_branch_id: "branch-id".into(),
        branches: vec![],
        attachments: vec![],
        messages: vec![reply],
    }
}

#[test]
fn the_json_export_says_whether_a_reply_was_cut_at_the_output_limit() {
    for cut in [true, false] {
        let conversation = conversation_with_reply(MessageState::Final, cut);
        let rendered = render_conversation_json(&conversation).expect("JSON should serialize");
        let value: serde_json::Value = serde_json::from_str(&rendered).expect("JSON should parse");

        assert_eq!(
            value["messages"][0]["generation"]["outputLimitReached"],
            cut
        );
    }
}

#[test]
fn the_markdown_export_names_the_output_limit_for_a_cut_reply_only() {
    let cut = render_conversation_markdown(&conversation_with_reply(MessageState::Final, true));
    let whole = render_conversation_markdown(&conversation_with_reply(MessageState::Final, false));

    assert!(cut.contains("> Output: Stopped at the output limit"));
    assert!(!whole.contains("output limit"));
}

#[test]
fn the_markdown_export_keeps_the_state_of_a_cut_reply_that_is_not_final() {
    let markdown =
        render_conversation_markdown(&conversation_with_reply(MessageState::Cancelled, true));

    assert!(markdown.contains("> Status: Cancelled"));
    assert!(markdown.contains("> Output: Stopped at the output limit"));
}
