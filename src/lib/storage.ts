/** Typed frontend boundary for Rust-owned durable conversation storage. */

import { convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core";
import { formatBytes } from "./chat";
import type { Usage } from "./inference";
import type { Attachment } from "./presentation";
import type { BackupOutcome, ConversationExportOutcome, RestoreOutcome } from "./storage-transfer";

export {
  backgroundWorkNote,
  conversationExportFeedback,
  missingFilesNote,
  missingFilesUncheckedNote,
  recoveryMarkerNote,
  safetyCopyNote,
} from "./storage-transfer";
export { storageErrorFromUnknown } from "./storage-error";
export type {
  BackupOutcome,
  ConversationExportFormat,
  ConversationExportOutcome,
  RestoreOutcome,
} from "./storage-transfer";

/** Durable message states supported by the initial SQLite schema. */
export type StoredMessageState = "partial" | "final" | "cancelled" | "failed";

/** Local quality rating attached to one durable assistant response. */
export type ResponseRating = "good" | "poor";

/** Durable identity linking a native generation to its persisted user request. */
export type ProviderRunContext = {
  conversationId: string;
  requestMessageId: string;
};

/** Persisted native generation provenance linked to one assistant response. */
export type StoredProviderRun = {
  id: string;
  state: "running" | "completed" | "cancelled" | "failed";
  reasoningEffort: "off" | "low";
  startedAtMs: number;
  completedAtMs: number | null;
  errorCode: string | null;
  usage: Usage | null;
  outputLimitReached: boolean;
  toolInvocations: StoredToolInvocation[];
};

/** One append-only tool call reconstructed without native or provider call identities. */
export type StoredToolInvocation = {
  ordinal: number;
  toolName: string;
  arguments: unknown;
  audit: StoredToolAudit;
  result: StoredToolResult | null;
  createdAtMs: number;
};

/** Native-owned execution classification and terminal summary for one tool call. */
export type StoredToolAudit = {
  policy: "legacy" | "safe" | "approval_required" | "unregistered";
  approval: StoredToolApproval | null;
  outcome:
    | "success"
    | "unsupported_tool"
    | "invalid_arguments"
    | "approval_required"
    | "unavailable"
    | "execution_failed"
    | "output_too_large"
    | "legacy_error"
    | null;
  durationMs: number | null;
};

/** One immutable native decision reconstructed without provider call identity. */
export type StoredToolApproval = {
  decision: "approved" | "denied";
  decidedAtMs: number;
};

/** One structured tool outcome linked to a retained call. */
export type StoredToolResult = {
  output: unknown;
  isError: boolean;
  createdAtMs: number;
};

/** Stable storage failure returned by native commands. */
export type StorageError = {
  code: "invalid_request" | "not_found" | "recovery_required" | "internal";
  message: string;
};

/** Path-redacted native state for startup integrity and automatic recovery. */
export type StorageRecoveryStatus = {
  state: "ready" | "recovery_required";
  automaticBackupCount: number;
  latestAutomaticBackupAtMs: number | null;
  /** An unfinished restore's safety copy was expected but cannot be offered, so the latest point may be older (#287). */
  interruptedRestoreCopyUnavailable: boolean;
};

/** Path-free native extraction metadata that deliberately omits extracted text. */
export type AttachmentExtraction = {
  state: "pending" | "ready" | "unsupported" | "failed";
  format: "plain_text" | "markdown" | "pdf" | "docx" | null;
  characterCount: number | null;
  pageCount: number | null;
  errorCode: string | null;
};

/** Path-free readiness for later native text indexing. */
export type AttachmentIndexing = {
  state: "waiting_for_extraction" | "indexable" | "unsupported" | "blocked";
};

/** Path-free native image normalization metadata that omits derivative identity, bytes, and paths. */
export type ImageNormalization = {
  state: "pending" | "ready" | "unsupported" | "failed";
  format: "jpeg" | "png" | null;
  width: number | null;
  height: number | null;
  byteSize: number | null;
  errorCode: string | null;
};

/** Safe durable attachment metadata that deliberately omits every filesystem path and extracted text. */
export type StoredAttachment = {
  id: string;
  displayName: string;
  mimeType: string;
  byteSize: number;
  extraction: AttachmentExtraction;
  indexing: AttachmentIndexing;
  normalization: ImageNormalization;
};

/** Native-owned source category exposed without filesystem identity or source bytes. */
export type GeneratedImageSourceType = "attachment" | "generated_asset";

/** Path-free snapshot of one ordered source retained for exact image editing lineage. */
export type StoredGeneratedImageSource = {
  ordinal: number;
  sourceType: GeneratedImageSourceType;
  sourceId: string;
  mediaType: "image/jpeg" | "image/png";
  width: number;
  height: number;
  byteSize: number;
};

/** Path-free assistant-generated image metadata with exact model and execution provenance. */
export type StoredGeneratedAsset = {
  id: string;
  ordinal: number;
  status: "pending" | "completed" | "cancelled" | "failed";
  mediaType: "image/png" | null;
  width: number | null;
  height: number | null;
  byteSize: number | null;
  providerId: string;
  modelId: string;
  execution: "cloud" | "local";
  seed: number | null;
  errorCode: string | null;
  createdAtMs: number;
  sources: StoredGeneratedImageSource[];
};

/** Path-redacted result of opening or exporting one generated image. */
export type GeneratedAssetActionOutcome = {
  status: "opened" | "saved" | "cancelled";
  fileName: string | null;
};

/** Safe native ingestion metadata including whether retained content was reused. */
export type IngestedAttachment = StoredAttachment & {
  duplicate: boolean;
};

/** One path-redacted attachment rejection returned alongside successful selections. */
export type AttachmentRejection = {
  displayName: string;
  message: string;
};

/** Native multi-file picker result with independently accepted and rejected files. */
export type AttachmentIngestOutcome = {
  status: "selected" | "cancelled";
  attachments: IngestedAttachment[];
  rejections: AttachmentRejection[];
};

/** One conversation row used by navigation. */
export type ConversationSummary = {
  id: string;
  title: string;
  updatedAtMs: number;
  lifecycle: ConversationLifecycle;
  memoryExcluded: boolean;
};

/** One native-ranked conversation search result that opens the branch containing its match. */
export type ConversationSearchResult = {
  conversationId: string;
  title: string;
  snippet: string;
  branchId: string;
  updatedAtMs: number;
  lifecycle: Exclude<ConversationLifecycle, "deleted">;
};

/** Recoverable lifecycle state used by conversation navigation. */
export type ConversationLifecycle = "active" | "archived" | "deleted";

/** One non-empty date bucket used by active conversation navigation. */
export type ConversationDateGroup = {
  label: "Today" | "Yesterday" | "Previous 7 days" | "Older";
  conversations: ConversationSummary[];
};

const MILLISECONDS_PER_DAY = 86_400_000;
const PREVIOUS_DAYS_LIMIT = 7;
const TOOL_JSON_INDENT_SPACES = 2;
const ATTACHMENT_EXTRACTION_FAILURE_LABELS: Record<string, string> = {
  content_too_large: "Text too large to extract",
  docx_archive_limit_exceeded: "DOCX archive is too complex",
  docx_encrypted: "Encrypted DOCX not supported",
  docx_invalid: "DOCX could not be read",
  docx_no_text: "DOCX has no extractable text",
  docx_xml_limit_exceeded: "DOCX document is too complex",
  docx_xml_invalid: "DOCX document XML could not be read",
  pdf_encrypted: "Encrypted PDF not supported",
  pdf_extraction_failed: "PDF text extraction failed",
  pdf_invalid: "PDF could not be read",
  pdf_no_text: "PDF has no extractable text",
  pdf_page_limit_exceeded: "PDF has too many pages",
};
const ATTACHMENT_PREVIEW_PROTOCOL = "bottie-attachment";

/** Formats structured native tool data as inert readable JSON. */
export function formatToolPayload(value: unknown): string {
  return JSON.stringify(value, null, TOOL_JSON_INDENT_SPACES);
}

/** One persisted text/reasoning message. */
export type StoredMessage = {
  id: string;
  role: "user" | "assistant";
  text: string;
  reasoning: string | null;
  state: StoredMessageState;
  providerId: string | null;
  modelId: string | null;
  providerRun: StoredProviderRun | null;
  rating: ResponseRating | null;
  attachments: StoredAttachment[];
  generatedAssets: StoredGeneratedAsset[];
  createdAtMs: number;
};

/** One selectable durable conversation branch. */
export type ConversationBranch = {
  id: string;
  name: string;
};

/** One reconstructed durable conversation. */
export type StoredConversation = {
  id: string;
  title: string;
  currentBranchId: string;
  branches: ConversationBranch[];
  attachments: StoredAttachment[];
  messages: StoredMessage[];
};

/** Native result for one atomic edit-and-regenerate branch creation. */
export type ForkedConversation = {
  conversation: StoredConversation;
  requestMessageId: string;
};

/** Produces the stable browser-preview storage failure. */
function unavailableInBrowser(): StorageError {
  return {
    code: "internal",
    message: "Conversation storage is available only in the native Bottie app.",
  };
}

/** Lists recent conversations for the local profile. */
export async function listConversations(): Promise<ConversationSummary[]> {
  if (!isTauri()) return [];
  return invoke<ConversationSummary[]>("list_conversations");
}

/** Searches active and archived conversation titles and user-visible message text. */
export async function searchConversations(query: string): Promise<ConversationSearchResult[]> {
  if (!isTauri()) return [];
  return invoke<ConversationSearchResult[]>("search_conversations", { query });
}

/** Creates one empty durable conversation. */
export async function createConversation(title: string): Promise<StoredConversation> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredConversation>("create_conversation", { title });
}

/** Loads one conversation and its ordered messages. */
export async function loadConversation(conversationId: string): Promise<StoredConversation> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredConversation>("load_conversation", { conversationId });
}

/** Opens the native picker and ingests selected bytes without receiving local paths. */
export async function ingestAttachments(): Promise<AttachmentIngestOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<AttachmentIngestOutcome>("ingest_attachments");
}

/** Saves Markdown plus any referenced retained files without exposing its destination path. */
export async function exportConversationMarkdown(conversationId: string): Promise<ConversationExportOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ConversationExportOutcome>("export_conversation_markdown", { conversationId });
}

/** Saves versioned JSON plus any referenced retained files without exposing its destination path. */
export async function exportConversationJson(conversationId: string): Promise<ConversationExportOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ConversationExportOutcome>("export_conversation_json", { conversationId });
}

/** Saves eligible selected lineages and referenced retained files as one portable export. */
export async function exportConversationBatchJson(): Promise<ConversationExportOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ConversationExportOutcome>("export_conversation_batch_json");
}

/** Opens one completed selected-branch generated image in the native default viewer. */
export async function openGeneratedAsset(assetId: string): Promise<GeneratedAssetActionOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<GeneratedAssetActionOutcome>("open_generated_asset", { assetId });
}

/** Exports one completed selected-branch generated image through a native Save dialog. */
export async function exportGeneratedAsset(assetId: string): Promise<GeneratedAssetActionOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<GeneratedAssetActionOutcome>("export_generated_asset", { assetId });
}

/** Deletes one confirmed selected-branch output and returns the refreshed conversation. */
export async function deleteGeneratedAsset(assetId: string): Promise<StoredConversation | null> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredConversation | null>("delete_generated_asset", { assetId });
}

/** Saves a verified SQLite snapshot with embedded retained and normalized attachment bytes. */
export async function backupConversationStore(): Promise<BackupOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<BackupOutcome>("backup_conversation_store");
}

/** Restores a validated SQLite snapshot and embedded attachment bytes after native confirmation. */
export async function restoreConversationStore(): Promise<RestoreOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<RestoreOutcome>("restore_conversation_store");
}

/** Reads corruption state and verified automatic-backup availability without receiving native paths. */
export async function getStorageRecoveryStatus(): Promise<StorageRecoveryStatus> {
  if (!isTauri()) {
    return {
      state: "ready",
      automaticBackupCount: 0,
      latestAutomaticBackupAtMs: null,
      interruptedRestoreCopyUnavailable: false,
    };
  }
  return invoke<StorageRecoveryStatus>("get_storage_recovery_status");
}

/** Restores the newest verified recovery point (automatic snapshot or unfinished restore's safety copy) natively. */
export async function restoreLatestAutomaticBackup(): Promise<RestoreOutcome> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<RestoreOutcome>("restore_latest_automatic_backup");
}

/** Loads the exact conversation selected by the local profile, when present. */
export async function loadLastOpenConversation(): Promise<StoredConversation | null> {
  if (!isTauri()) return null;
  return invoke<StoredConversation | null>("load_last_open_conversation");
}

/** Records an intentional blank new-chat view for the local profile. */
export async function clearLastOpenConversation(): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("clear_last_open_conversation");
}

/** Appends one final user message through the narrow native storage command. */
export async function appendConversationMessage(
  conversationId: string,
  text: string,
  attachmentIds: string[] = [],
): Promise<StoredMessage> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredMessage>("append_conversation_message", { conversationId, text, attachmentIds });
}

/** Adds retained files to durable conversation scope and returns its complete ordered context. */
export async function addConversationAttachments(
  conversationId: string,
  attachmentIds: string[],
): Promise<StoredAttachment[]> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredAttachment[]>("add_conversation_attachments", { conversationId, attachmentIds });
}

/** Removes one conversation-scoped association while retaining its deduplicated content. */
export async function removeConversationAttachment(
  conversationId: string,
  attachmentId: string,
): Promise<StoredAttachment[]> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredAttachment[]>("remove_conversation_attachment", { conversationId, attachmentId });
}

/** Removes one visible message association while native storage retains the deduplicated content. */
export async function removeConversationMessageAttachment(
  conversationId: string,
  messageId: string,
  attachmentId: string,
): Promise<StoredMessage> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredMessage>("remove_conversation_message_attachment", {
    conversationId,
    messageId,
    attachmentId,
  });
}

/** Forks one visible user message onto a newly selected durable branch. */
export async function branchConversationMessage(
  conversationId: string,
  messageId: string,
  text: string,
): Promise<ForkedConversation> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ForkedConversation>("branch_conversation_message", { conversationId, messageId, text });
}

/** Selects one durable branch and reconstructs its visible message lineage. */
export async function selectConversationBranch(conversationId: string, branchId: string): Promise<StoredConversation> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<StoredConversation>("select_conversation_branch", { conversationId, branchId });
}

/** Sets or clears the local quality rating for one durable assistant response. */
export async function rateConversationResponse(
  conversationId: string,
  messageId: string,
  rating: ResponseRating | null,
): Promise<ResponseRating | null> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ResponseRating | null>("rate_conversation_response", { conversationId, messageId, rating });
}

/** Renames one active or archived conversation. */
export async function renameConversation(conversationId: string, title: string): Promise<ConversationSummary> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ConversationSummary>("rename_conversation", { conversationId, title });
}

/** Moves one conversation into or out of the archive. */
export async function setConversationArchived(conversationId: string, archived: boolean): Promise<ConversationSummary> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ConversationSummary>("set_conversation_archived", { conversationId, archived });
}

/** Moves one conversation to recoverable trash. */
export async function deleteConversation(conversationId: string): Promise<ConversationSummary> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ConversationSummary>("delete_conversation", { conversationId });
}

/** Restores one trashed conversation to the active recent list. */
export async function restoreConversation(conversationId: string): Promise<ConversationSummary> {
  if (!isTauri()) throw unavailableInBrowser();
  return invoke<ConversationSummary>("restore_conversation", { conversationId });
}

/** Selects one lifecycle group while preserving the native store's ordering. */
export function conversationsForLifecycle(
  conversations: ConversationSummary[],
  lifecycle: ConversationLifecycle,
): ConversationSummary[] {
  return conversations.filter((conversation) => conversation.lifecycle === lifecycle);
}

/** Reports whether at least one non-trashed conversation is available for batch export. */
export function canBatchExportConversations(conversations: ConversationSummary[]): boolean {
  return conversations.some((conversation) => conversation.lifecycle !== "deleted");
}

/** Merges native attachment metadata into the current draft without repeating content. */
export function mergeIngestedAttachments(current: Attachment[], ingested: IngestedAttachment[]): Attachment[] {
  const merged = [...current];
  const retainedIds = new Set(current.map((attachment) => attachment.id));
  for (const attachment of ingested) {
    if (retainedIds.has(attachment.id)) continue;
    retainedIds.add(attachment.id);
    merged.push(storedAttachmentToPresentation(attachment));
  }
  return merged;
}

/** Maps path-free durable attachment metadata into the shared presentation shape. */
export function storedAttachmentToPresentation(attachment: StoredAttachment): Attachment {
  return {
    id: attachment.id,
    name: attachment.displayName,
    size: formatBytes(attachment.byteSize),
    kind: attachment.mimeType.startsWith("image/") ? "image" : "file",
    mimeType: attachment.mimeType,
    previewUrl:
      attachment.normalization.state === "ready" && isTauri()
        ? convertFileSrc(attachment.id, ATTACHMENT_PREVIEW_PROTOCOL)
        : null,
    extraction: attachment.extraction,
    indexing: attachment.indexing,
    normalization: attachment.normalization,
  };
}

/** Describes native extraction state without exposing retained text to the WebView. */
export function attachmentExtractionLabel(extraction: AttachmentExtraction): string {
  if (extraction.state === "ready") {
    if (extraction.format === "pdf") {
      const pageLabel = extraction.pageCount === 1 ? "1 page" : `${extraction.pageCount ?? 0} pages`;
      return `PDF text ready locally · ${pageLabel}`;
    }
    if (extraction.format === "docx") return "DOCX text ready locally";
    return extraction.format === "markdown" ? "Markdown ready locally" : "Text ready locally";
  }
  if (extraction.state === "unsupported") return "No text extraction";
  if (extraction.state === "pending") return "Text extraction pending";
  return ATTACHMENT_EXTRACTION_FAILURE_LABELS[extraction.errorCode ?? ""] ?? "Text extraction failed";
}

/** Groups active conversations by local calendar recency while preserving native ordering. */
export function activeConversationDateGroups(
  conversations: ConversationSummary[],
  nowMs = Date.now(),
): ConversationDateGroup[] {
  const groups = new Map<ConversationDateGroup["label"], ConversationSummary[]>();
  const today = localCalendarDay(nowMs);
  for (const conversation of conversationsForLifecycle(conversations, "active")) {
    const ageDays = today - localCalendarDay(conversation.updatedAtMs);
    const label = dateGroupLabel(ageDays);
    const group = groups.get(label);
    if (group) group.push(conversation);
    else groups.set(label, [conversation]);
  }
  return (["Today", "Yesterday", "Previous 7 days", "Older"] as const)
    .map((label) => ({ label, conversations: groups.get(label) ?? [] }))
    .filter((group) => group.conversations.length > 0);
}

/** Converts a timestamp's local calendar date into a timezone-independent day number. */
function localCalendarDay(timestampMs: number): number {
  const date = new Date(timestampMs);
  return Math.floor(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / MILLISECONDS_PER_DAY);
}

/** Selects the stable navigation label for a calendar-day age. */
function dateGroupLabel(ageDays: number): ConversationDateGroup["label"] {
  if (ageDays <= 0) return "Today";
  if (ageDays === 1) return "Yesterday";
  if (ageDays <= PREVIOUS_DAYS_LIMIT) return "Previous 7 days";
  return "Older";
}
