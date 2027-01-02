//! Markdown rendering of one selected conversation lineage for the conversation export.

use std::fmt::Write;

use super::super::{
    MessageState, ResponseRating, StoredConversation, StoredMessage, StoredRole,
    ToolApprovalDecision,
    portable_export::{write_attachment_markdown_section, write_generated_asset_markdown_section},
    tools,
};

/// Renders user content verbatim and assistant Markdown with explicit reasoning and response sections.
pub(in crate::storage) fn render_conversation_markdown(
    conversation: &StoredConversation,
) -> String {
    let mut markdown = format!("# {}\n", conversation.title);
    write_attachment_markdown_section(
        &mut markdown,
        &conversation.attachments,
        "Conversation attachments",
    );
    for message in &conversation.messages {
        markdown.push_str("\n## ");
        markdown.push_str(match message.role {
            StoredRole::User => "User",
            StoredRole::Assistant => "Assistant",
        });
        markdown.push_str("\n\n");
        if message.role == StoredRole::Assistant {
            write_assistant_metadata(&mut markdown, message);
            write_assistant_content(&mut markdown, message);
        } else {
            markdown.push_str(&message.text);
            markdown.push('\n');
            write_attachment_markdown_section(&mut markdown, &message.attachments, "Attachments");
        }
    }
    markdown
}

/// Writes provider, model, non-final state, a cut at the output limit, and local rating without exposing
/// internal identifiers.
fn write_assistant_metadata(markdown: &mut String, message: &StoredMessage) {
    let mut metadata = Vec::new();
    if let Some(provider_id) = message.provider_id.as_deref() {
        metadata.push(format!("Provider: {}", inline_code(provider_id)));
    }
    if let Some(model_id) = message.model_id.as_deref() {
        metadata.push(format!("Model: {}", inline_code(model_id)));
    }
    if let Some(status) = export_status(message.state) {
        metadata.push(format!("Status: {status}"));
    }
    // Its own line, because a cut reply can also be cancelled or failed.
    if message
        .provider_run
        .as_ref()
        .is_some_and(|run| run.output_limit_reached)
    {
        metadata.push("Output: Stopped at the output limit".into());
    }
    if let Some(rating) = message.rating {
        metadata.push(format!(
            "Rating: {}",
            match rating {
                ResponseRating::Good => "Good",
                ResponseRating::Poor => "Poor",
            }
        ));
    }
    for (index, line) in metadata.iter().enumerate() {
        let hard_break = if index + 1 == metadata.len() {
            ""
        } else {
            "  "
        };
        writeln!(markdown, "> {line}{hard_break}").expect("writing to a string cannot fail");
    }
    if !metadata.is_empty() {
        markdown.push('\n');
    }
}

/// Writes reasoning separately from the assistant response while preserving their exact source text.
fn write_assistant_content(markdown: &mut String, message: &StoredMessage) {
    write_generated_asset_markdown_section(markdown, &message.generated_assets);
    if let Some(reasoning) = message.reasoning.as_deref() {
        markdown.push_str("### Reasoning\n\n");
        markdown.push_str(reasoning);
        markdown.push_str("\n\n");
    }
    let tools = message
        .provider_run
        .as_ref()
        .map(|run| run.tool_invocations.as_slice())
        .unwrap_or_default();
    write_tool_activity(markdown, tools);
    if !message.text.is_empty() && (message.reasoning.is_some() || !tools.is_empty()) {
        markdown.push_str("### Response\n\n");
    }
    markdown.push_str(&message.text);
    markdown.push('\n');
}

/// Writes ordered tool arguments and outcomes as inert structured JSON.
fn write_tool_activity(markdown: &mut String, tools: &[tools::StoredToolInvocation]) {
    if tools.is_empty() {
        return;
    }
    markdown.push_str("### Tool activity\n\n");
    for tool in tools {
        writeln!(markdown, "#### {}\n", inline_code(&tool.tool_name))
            .expect("writing to a string cannot fail");
        write_tool_audit(markdown, &tool.audit);
        markdown.push_str("**Arguments**\n\n");
        write_json_fence(markdown, &tool.arguments);
        match &tool.result {
            Some(result) => {
                markdown.push_str(if result.is_error {
                    "**Error result**\n\n"
                } else {
                    "**Result**\n\n"
                });
                write_json_fence(markdown, &result.output);
            }
            None => markdown.push_str("**Result:** Pending\n\n"),
        }
    }
}

/// Writes one compact provider-neutral audit summary without opaque call identity.
fn write_tool_audit(markdown: &mut String, audit: &tools::StoredToolAudit) {
    let policy = match audit.policy {
        tools::ToolAuditPolicy::Legacy => "Legacy record",
        tools::ToolAuditPolicy::Safe => "Read-only",
        tools::ToolAuditPolicy::ApprovalRequired => "Approval required",
        tools::ToolAuditPolicy::Unregistered => "Unregistered",
    };
    let outcome = match audit.outcome {
        None => "Pending",
        Some(tools::ToolAuditOutcome::Success) => "Succeeded",
        Some(tools::ToolAuditOutcome::UnsupportedTool) => "Unsupported tool",
        Some(tools::ToolAuditOutcome::InvalidArguments) => "Invalid arguments",
        Some(tools::ToolAuditOutcome::ApprovalRequired) => "Approval required",
        Some(tools::ToolAuditOutcome::Unavailable) => "Source unavailable",
        Some(tools::ToolAuditOutcome::ExecutionFailed) => "Execution failed",
        Some(tools::ToolAuditOutcome::OutputTooLarge) => "Output too large",
        Some(tools::ToolAuditOutcome::LegacyError) => "Legacy error",
    };
    writeln!(markdown, "**Audit:** {policy} · {outcome}").expect("writing to a string cannot fail");
    if let Some(approval) = &audit.approval {
        let decision = match approval.decision {
            ToolApprovalDecision::Approved => "Approved once",
            ToolApprovalDecision::Denied => "Denied",
        };
        writeln!(markdown, "**Decision:** {decision}").expect("writing to a string cannot fail");
    }
    if let Some(duration_ms) = audit.duration_ms {
        writeln!(markdown, "**Native execution:** {duration_ms} ms")
            .expect("writing to a string cannot fail");
    }
    markdown.push('\n');
}

/// Writes deterministic pretty JSON inside a Markdown fence safe for embedded backticks.
fn write_json_fence(markdown: &mut String, value: &serde_json::Value) {
    let json = serde_json::to_string_pretty(value).expect("retained JSON values always serialize");
    let longest_run = json
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat((longest_run + 1).max(3));
    writeln!(markdown, "{fence}json\n{json}\n{fence}\n").expect("writing to a string cannot fail");
}

/// Maps retained incomplete outcomes to stable human-readable export labels.
fn export_status(state: MessageState) -> Option<&'static str> {
    match state {
        MessageState::Partial => Some("Interrupted"),
        MessageState::Cancelled => Some("Cancelled"),
        MessageState::Failed => Some("Failed"),
        MessageState::Final => None,
    }
}

/// Wraps one normalized metadata value in a code span that tolerates embedded backticks.
fn inline_code(value: &str) -> String {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let longest_run = value
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest_run + 1);
    if value.starts_with('`')
        || value.starts_with(' ')
        || value.ends_with('`')
        || value.ends_with(' ')
    {
        format!("{fence} {value} {fence}")
    } else {
        format!("{fence}{value}{fence}")
    }
}
