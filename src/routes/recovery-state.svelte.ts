/** Reactive presentation state for native local-data integrity and guided recovery. */

import { isTauri } from "@tauri-apps/api/core";

import { getStorageRecoveryStatus, storageErrorFromUnknown, type StorageRecoveryStatus } from "#lib/storage.ts";

import type { ConversationState } from "./conversation-state.svelte";

/** Owns startup integrity status and coordinates restoration before normal conversation access resumes. */
export class RecoveryState {
  status = $state<StorageRecoveryStatus | null>(
    isTauri()
      ? null
      : {
          state: "ready",
          automaticBackupCount: 0,
          latestAutomaticBackupAtMs: null,
          interruptedRestoreCopyUnavailable: false,
        },
  );
  /**
   * A restore replaced the data but reloading or re-checking it failed (#235, #254). Restoring again would overwrite
   * the recovered data, so the screen disables restore until relaunch.
   */
  recheckFailed = $state(false);
  /**
   * Why the startup status read failed, or null. The store may be paused (#277), so a failed read blocks startup
   * with this message and a retry button instead of showing a chat UI whose every command would fail (#284).
   */
  startupError = $state<string | null>(null);

  /**
   * Whether the store is known to be usable. While the status is unread, failed (#284) or paused, the startup or
   * recovery screen is up and app shortcuts must not reach the store behind it (#288).
   */
  get isReady(): boolean {
    return this.status?.state === "ready";
  }

  /** Loads path-redacted native integrity state and reports whether normal startup may continue. */
  async initialize(): Promise<boolean> {
    try {
      this.status = await getStorageRecoveryStatus();
      return this.status.state === "ready";
    } catch (error) {
      console.warn("Could not read local data recovery status", error);
      this.startupError = storageErrorFromUnknown(error).message.replace(/\.$/, "");
      return false;
    }
  }

  /**
   * Re-reads native status after a failed restore, which may have paused the store (#274): a paused status then
   * shows the recovery screen. If the re-read itself fails, the store may be paused, so the status is dropped to
   * unknown: the startup-error screen replaces the chat UI and app shortcuts stop (#280, #291). That screen carries
   * the restore message, which may say to restore the safety copy. Its "Check again" reruns startup, which shows
   * the recovery screen if the store is paused (#277). Never rejects.
   */
  async recheckAfterFailedRestore(history: ConversationState): Promise<void> {
    try {
      this.status = await getStorageRecoveryStatus();
    } catch (error) {
      console.warn("Could not re-check local data after a failed restore", error);
      const reason = storageErrorFromUnknown(error).message.replace(/\.$/, "");
      const restore = history.backups.backupFeedback?.replace(/\.$/, "");
      this.startupError = `${reason} after a failed restore${restore ? ` (${restore})` : ""}`;
      this.status = null;
    }
  }

  /**
   * Restores one guided recovery point and confirms that native conversation access resumed. Never rejects:
   * the caller runs it with `void`, so a failed status check is shown on the recovery screen instead (#235).
   */
  async restore(
    history: ConversationState,
    source: "manual" | "automatic",
  ): Promise<Awaited<ReturnType<ConversationState["backups"]["restoreBackup"]>>> {
    const messages = await history.backups.restoreBackup(source);
    if (messages === null) {
      // Only ever set: once restore is locked, only a relaunch may unlock it.
      if (history.backups.restoreReloadFailed) this.recheckFailed = true;
      return null;
    }
    try {
      this.status = await getStorageRecoveryStatus();
    } catch (error) {
      // The data was already replaced, so keep the restore message and add why the screen stayed.
      console.warn("Could not re-check local data after restore", error);
      const reason = storageErrorFromUnknown(error).message.replace(/\.$/, "");
      const restored = history.backups.backupFeedback ?? "Restored local data";
      history.backups.backupFeedback = `${restored} · Checking the restored data failed: ${reason}. Relaunch Bottie to check again.`;
      history.backups.backupWarning = true;
      this.recheckFailed = true;
      return null;
    }
    return this.status.state === "ready" ? messages : null;
  }
}
