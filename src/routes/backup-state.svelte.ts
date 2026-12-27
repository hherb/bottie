/** Conversation export, data backup and restore, with the feedback each shows in Settings. */

import type { Message } from "#lib/presentation.ts";
import {
  backupConversationStore,
  conversationExportFeedback,
  missingFilesNote,
  missingFilesUncheckedNote,
  backgroundWorkNote,
  safetyCopyNote,
  recoveryMarkerNote,
  exportConversationBatchJson,
  exportConversationJson,
  exportConversationMarkdown,
  restoreConversationStore,
  restoreLatestAutomaticBackup,
  storageErrorFromUnknown,
  type ConversationExportFormat,
  type StorageError,
} from "#lib/storage.ts";
import type { ConversationState } from "./conversation-state.svelte";

/** The parts of conversation state an export or restore reads and resets; `isManaging` serializes them. */
export type BackupHost = Pick<
  ConversationState,
  "isManaging" | "storageError" | "activeConversationId" | "initialize" | "clearSearch" | "clearSelection"
>;

/** Owns export, backup and restore runs and their feedback; one runs at a time, under the host's lock. */
export class BackupState {
  isExporting = $state(false);
  isBackingUp = $state(false);
  isRestoring = $state(false);
  exportFeedback = $state<string | null>(null);
  exportFailed = $state(false);
  backupFeedback = $state<string | null>(null);
  backupFailed = $state(false);
  /** The backup or restore succeeded but left something for the user to act on (missing files, restart). */
  backupWarning = $state(false);
  /** The last restore replaced the data but reloading it failed, so restoring again would overwrite it (#254). */
  restoreReloadFailed = false;

  constructor(private readonly history: BackupHost) {}

  /** Opens the native Save dialog for the selected lineage and reports only its leaf filename. */
  async exportMarkdown(): Promise<void> {
    await this.exportConversation("markdown");
  }

  /** Opens the native Save dialog for a portable selected-lineage JSON document. */
  async exportJson(): Promise<void> {
    await this.exportConversation("json");
  }

  /** Opens the native Save dialog for all active and archived selected lineages as JSON. */
  async exportBatchJson(): Promise<void> {
    await this.exportConversation("batch-json");
  }

  /** Runs one path-redacted native export flow and owns its shared presentation feedback. */
  private async exportConversation(format: ConversationExportFormat): Promise<void> {
    if ((format !== "batch-json" && !this.history.activeConversationId) || this.history.isManaging) return;
    this.history.isManaging = true;
    this.isExporting = true;
    this.exportFeedback = null;
    this.exportFailed = false;
    this.backupFeedback = null;
    this.backupFailed = false;
    this.backupWarning = false;
    try {
      const outcome =
        format === "batch-json"
          ? await exportConversationBatchJson()
          : format === "markdown"
            ? await exportConversationMarkdown(this.history.activeConversationId!)
            : await exportConversationJson(this.history.activeConversationId!);
      if (outcome.status === "saved") {
        this.exportFeedback = conversationExportFeedback(format, outcome.fileName);
      }
      this.history.storageError = null;
    } catch (error) {
      this.history.storageError = storageErrorFromUnknown(error);
      this.exportFeedback = this.history.storageError.message;
      this.exportFailed = true;
    } finally {
      this.isExporting = false;
      this.history.isManaging = false;
    }
  }

  /** Opens the native Save dialog for a complete SQLite snapshot and reports only its leaf filename. */
  async backup(): Promise<void> {
    if (this.history.isManaging) return;
    this.history.isManaging = true;
    this.isBackingUp = true;
    this.backupFeedback = null;
    this.backupFailed = false;
    this.backupWarning = false;
    this.exportFeedback = null;
    this.exportFailed = false;
    try {
      const outcome = await backupConversationStore();
      if (outcome.status === "saved") {
        this.backupFeedback = `Backed up ${outcome.fileName ?? "local data"}${missingFilesNote(outcome.missingFiles, outcome.damagedFiles)}`;
        this.backupWarning = outcome.missingFiles > 0 || outcome.damagedFiles > 0;
      }
      this.history.storageError = null;
    } catch (error) {
      this.history.storageError = storageErrorFromUnknown(error);
      this.backupFeedback = this.history.storageError.message;
      this.backupFailed = true;
    } finally {
      this.isBackingUp = false;
      this.history.isManaging = false;
    }
  }

  /** Restores one confirmed native recovery point, refreshes durable state, and reports preserved local data. */
  async restoreBackup(source: "manual" | "automatic" = "manual"): Promise<Message[] | null> {
    // Reset before the guard: PageState reads it after every call, so an earlier failure must not clear a live view.
    this.restoreReloadFailed = false;
    if (this.history.isManaging) return null;
    this.history.isManaging = true;
    this.isRestoring = true;
    this.backupFeedback = null;
    this.backupFailed = false;
    this.backupWarning = false;
    this.exportFeedback = null;
    this.exportFailed = false;
    try {
      const outcome = source === "automatic" ? await restoreLatestAutomaticBackup() : await restoreConversationStore();
      if (outcome.status !== "restored") return null;
      this.history.clearSearch();
      this.history.storageError = null;
      const messages = await this.history.initialize();
      // The native restore already replaced the data, so a failed reload must not hide the preserved copy's name.
      const reloadError = this.history.storageError as StorageError | null;
      this.restoreReloadFailed = reloadError !== null;
      // The pre-restore conversation may not exist in the restored data, so nothing may act on it (#260).
      if (reloadError) this.history.clearSelection();
      const reloadNote = reloadError
        ? ` · Reloading the restored data failed: ${reloadError.message.replace(/\.$/, "")}. Relaunch Bottie to check again.`
        : "";
      const backupName = outcome.fileName ?? "local data";
      const preservedName = outcome.preservedCopyName ?? "preserved local data";
      this.backupFeedback = `Restored ${backupName} · preserved current data as ${preservedName}${missingFilesNote(outcome.missingFiles)}${missingFilesUncheckedNote(outcome.missingFilesUnchecked)}${backgroundWorkNote(outcome.backgroundWorkStopped)}${safetyCopyNote(outcome.safetyCopyMissingFiles, outcome.safetyCopyDamagedFiles)}${recoveryMarkerNote(outcome.recoveryMarkerLeft)}${reloadNote}`;
      this.backupWarning =
        outcome.missingFiles > 0 ||
        outcome.missingFilesUnchecked ||
        outcome.backgroundWorkStopped ||
        outcome.safetyCopyMissingFiles + outcome.safetyCopyDamagedFiles > 0 ||
        outcome.recoveryMarkerLeft ||
        reloadError !== null;
      return reloadError ? null : messages;
    } catch (error) {
      this.history.storageError = storageErrorFromUnknown(error);
      this.backupFeedback = this.history.storageError.message;
      this.backupFailed = true;
      return null;
    } finally {
      this.isRestoring = false;
      this.history.isManaging = false;
    }
  }
}
