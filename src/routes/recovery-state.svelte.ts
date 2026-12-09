/** Reactive presentation state for native local-data integrity and guided recovery. */

import { isTauri } from "@tauri-apps/api/core";

import { getStorageRecoveryStatus, storageErrorFromUnknown, type StorageRecoveryStatus } from "$lib/storage";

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
   * shows the recovery screen. If the re-read itself fails, the restore message says the data may need recovery
   * instead of the chat UI carrying on as if the store were ready (#280). Never rejects.
   */
  async recheckAfterFailedRestore(history: ConversationState): Promise<void> {
    try {
      this.status = await getStorageRecoveryStatus();
    } catch (error) {
      console.warn("Could not re-check local data after a failed restore", error);
      const reason = storageErrorFromUnknown(error).message.replace(/\.$/, "");
      const failure = history.backupFeedback ?? "Restore failed";
      // A paused store stays paused across a relaunch (#277), so relaunching brings up the recovery screen.
      history.backupFeedback = `${failure} · Checking local data failed: ${reason}. Local data may need recovery. Relaunch Bottie before using it.`;
    }
  }

  /**
   * Restores one guided recovery point and confirms that native conversation access resumed. Never rejects:
   * the caller runs it with `void`, so a failed status check is shown on the recovery screen instead (#235).
   */
  async restore(
    history: ConversationState,
    source: "manual" | "automatic",
  ): Promise<Awaited<ReturnType<ConversationState["restoreBackup"]>>> {
    const messages = await history.restoreBackup(source);
    if (messages === null) {
      // Only ever set: once restore is locked, only a relaunch may unlock it.
      if (history.restoreReloadFailed) this.recheckFailed = true;
      return null;
    }
    try {
      this.status = await getStorageRecoveryStatus();
    } catch (error) {
      // The data was already replaced, so keep the restore message and add why the screen stayed.
      console.warn("Could not re-check local data after restore", error);
      const reason = storageErrorFromUnknown(error).message.replace(/\.$/, "");
      const restored = history.backupFeedback ?? "Restored local data";
      history.backupFeedback = `${restored} · Checking the restored data failed: ${reason}. Relaunch Bottie to check again.`;
      history.backupWarning = true;
      this.recheckFailed = true;
      return null;
    }
    return this.status.state === "ready" ? messages : null;
  }
}
