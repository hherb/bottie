//! Results for the tool calls that a stopped run leaves open.

use rusqlite::{Transaction, params};
use serde_json::json;

use super::{
    StorageError, ToolApprovalDecision,
    tools::{ToolAuditOutcome, ToolAuditPolicy},
};

/// Gives every call of a stopped run that is still open its result, inside the transaction that closes the run.
///
/// Stop drops the run's task, so the code that waits for a tool never gets to record how the tool ended (#352).
/// `run_python` is the only tool that needs approval; its result has the shape `python_audit.rs` writes. The duration
/// stays empty, because the time since the call may be time spent waiting for the user.
pub(super) fn close_cancelled_tools(
    transaction: &Transaction<'_>,
    run_id: &str,
    cancelled_at_ms: i64,
) -> Result<(), StorageError> {
    let mut statement = transaction.prepare(
        "SELECT tool_invocations.id, tool_invocations.execution_policy, tool_approvals.decision
         FROM tool_invocations
         LEFT JOIN tool_approvals ON tool_approvals.tool_invocation_id = tool_invocations.id
         WHERE provider_run_id = ?1
           AND NOT EXISTS (SELECT 1 FROM tool_results
                           WHERE tool_results.tool_invocation_id = tool_invocations.id)",
    )?;
    let open = statement
        .query_map([run_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (invocation_id, policy, decision) in open {
        let (output, outcome) = if policy != ToolAuditPolicy::ApprovalRequired.as_str() {
            (
                json!({"ok": false, "error": {
                    "code": "execution_failed",
                    "message": "The reply was stopped before this tool finished.",
                }}),
                ToolAuditOutcome::ExecutionFailed,
            )
        } else if decision.as_deref() == Some(ToolApprovalDecision::Denied.as_str()) {
            (
                json!({"status": "denied"}),
                ToolAuditOutcome::ApprovalRequired,
            )
        } else {
            (
                json!({"status": "cancelled"}),
                ToolAuditOutcome::ExecutionFailed,
            )
        };
        transaction.execute(
            "INSERT INTO tool_results
             (id, tool_invocation_id, output_json, is_error, created_at_ms, outcome_code)
             VALUES (?1, ?2, ?3, 1, ?4, ?5)",
            params![
                uuid::Uuid::new_v4().to_string(),
                invocation_id,
                output.to_string(),
                cancelled_at_ms,
                outcome.as_str()
            ],
        )?;
    }
    Ok(())
}
