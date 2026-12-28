//! Closed provider-independent contract for a proposed bounded Python execution.

#![allow(dead_code, reason = "provider advertisement is intentionally deferred")]

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    ToolContractError, ToolContractErrorCode, ToolDefinition, argument_object, deserialize,
    invalid_arguments, require_bounded_string, require_only_fields,
};

/// Stable native name reserved for approval-required bounded Python execution.
pub(crate) const RUN_PYTHON_TOOL_NAME: &str = "run_python";
/// Maximum UTF-8 source bytes accepted by both the native proposal and standalone runner.
pub(crate) const MAX_PYTHON_SOURCE_BYTES: usize = 32 * 1_024;
/// Maximum Unicode scalar count accepted for the user-visible execution purpose.
pub(crate) const MAX_PYTHON_PURPOSE_CHARACTERS: usize = 512;

/// Exact proposal produced only after raw Python tool arguments pass the closed native contract.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct PythonToolArguments {
    /// Complete Python source shown to the user before any later execution.
    pub(crate) source: String,
    /// Short explanation shown beside the exact proposed source.
    pub(crate) purpose: String,
}

/// Returns the reserved Python definition without advertising it to any provider adapter.
pub(crate) fn python_tool_definition() -> ToolDefinition {
    ToolDefinition {
        name: RUN_PYTHON_TOOL_NAME,
        description: concat!(
            "Propose bounded Python source for isolated execution. Bottie must show the exact source and purpose ",
            "and obtain user approval before execution."
        ),
        input_schema: json!({
            "type": "object",
            "properties": {
                "source": {
                    "type": "string",
                    "description": concat!(
                        "Complete Python source to show for approval before execution. Refused: ",
                        "an encoding declaration other than UTF-8, a carriage return on its own, ",
                        "and text-direction control characters."
                    ),
                    "minLength": 1,
                    "maxLength": MAX_PYTHON_SOURCE_BYTES
                },
                "purpose": {
                    "type": "string",
                    "description": concat!(
                        "Brief user-visible explanation of why the source should run. Refused: ",
                        "text-direction control characters."
                    ),
                    "minLength": 1,
                    "maxLength": MAX_PYTHON_PURPOSE_CHARACTERS
                }
            },
            "required": ["source", "purpose"],
            "additionalProperties": false
        }),
    }
}

/// Validates exact source and purpose without launching, persisting, or approving the helper.
pub(crate) fn validate_python_tool_arguments(
    tool_name: &str,
    arguments: &Value,
) -> Result<PythonToolArguments, ToolContractError> {
    if tool_name != RUN_PYTHON_TOOL_NAME {
        return Err(ToolContractError {
            code: ToolContractErrorCode::UnsupportedTool,
            message: "The provider requested an unsupported native tool.",
        });
    }
    let object = argument_object(arguments)?;
    require_only_fields(object, &["source", "purpose"])?;
    require_bounded_string(object, "source", MAX_PYTHON_SOURCE_BYTES)?;
    require_bounded_string(object, "purpose", MAX_PYTHON_PURPOSE_CHARACTERS)?;
    let parsed: PythonToolArguments = deserialize(arguments)?;
    if parsed.source.len() > MAX_PYTHON_SOURCE_BYTES
        || parsed.source.contains('\0')
        || parsed.purpose.contains('\0')
        || !runs_as_shown(&parsed.source)
        || parsed.purpose.chars().any(reorders_text)
    {
        return Err(invalid_arguments());
    }
    Ok(parsed)
}

/// Whether Python runs `source` as the approval dialog shows it.
///
/// The dialog shows the source as text, and the runner writes the same bytes to a file that
/// Python reads. Three things make the two differ, and each can hide code from the user:
/// characters that reorder the text on screen, a carriage return on its own (a line end for
/// Python, nothing in the dialog), and an encoding declaration, which makes Python decode
/// the file a second time.
fn runs_as_shown(source: &str) -> bool {
    !source.chars().any(reorders_text)
        && !source.replace("\r\n", "").contains('\r')
        && !source.split('\n').take(2).any(declares_other_encoding)
}

/// Whether `character` changes the direction in which the text around it is drawn.
fn reorders_text(character: char) -> bool {
    matches!(
        character,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// Whether `line` is a comment that declares an encoding other than UTF-8.
///
/// Python looks in the first two lines for a comment that matches `coding[:=]\s*([-\w.]+)`
/// and decodes the file with the encoding named there. With `raw_unicode_escape`, the six
/// characters `\u000a` in a comment become a line end, and what follows them runs as code.
/// Every `coding` in the comment is checked, which is at least what Python accepts.
fn declares_other_encoding(line: &str) -> bool {
    let comment = line.trim_start_matches([' ', '\t', '\u{c}']);
    comment.starts_with('#')
        && comment.match_indices("coding").any(|(at, word)| {
            let Some(declared) = comment[at + word.len()..].strip_prefix([':', '=']) else {
                return false;
            };
            let name = declared
                .trim_start_matches([' ', '\t'])
                .chars()
                .take_while(|&character| {
                    character.is_alphanumeric() || matches!(character, '-' | '_' | '.')
                })
                .collect::<String>()
                .to_ascii_lowercase()
                .replace('_', "-");
            !matches!(name.as_str(), "" | "utf-8" | "utf8")
        })
}
