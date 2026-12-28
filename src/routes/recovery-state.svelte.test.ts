import { beforeEach, describe, expect, it, vi } from "vitest";

const storage = vi.hoisted(() => ({ getStorageRecoveryStatus: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("#lib/storage.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("#lib/storage.ts")>()),
  getStorageRecoveryStatus: storage.getStorageRecoveryStatus,
}));

import type { ConversationState } from "./conversation-state.svelte";
import { RecoveryState } from "./recovery-state.svelte";

/** The slice of ConversationState that `RecoveryState.restore` reads and writes. */
function history(): ConversationState {
  return {
    backups: {
      restoreBackup: vi.fn().mockResolvedValue([]),
      backupFeedback: "Restored backup.sqlite3 · preserved current data as copy.sqlite3",
      backupWarning: false,
      restoreReloadFailed: false,
    },
  } as unknown as ConversationState;
}

describe("RecoveryState.restore", () => {
  beforeEach(() => {
    storage.getStorageRecoveryStatus.mockReset();
  });

  it("returns the restored messages once the store reads as ready", async () => {
    storage.getStorageRecoveryStatus.mockResolvedValue({
      state: "ready",
      automaticBackupCount: 1,
      latestAutomaticBackupAtMs: 1,
      interruptedRestoreCopyUnavailable: false,
    });
    const recovery = new RecoveryState();

    await expect(recovery.restore(history(), "automatic")).resolves.toEqual([]);
    expect(recovery.status?.state).toBe("ready");
    expect(recovery.recheckFailed).toBe(false);
  });

  it("keeps the screen and warns when the post-restore check fails, instead of rejecting (#235)", async () => {
    storage.getStorageRecoveryStatus.mockRejectedValue(new Error("bridge down."));
    vi.spyOn(console, "warn").mockImplementation(() => {});
    const recovery = new RecoveryState();
    const conversations = history();

    await expect(recovery.restore(conversations, "manual")).resolves.toBeNull();
    expect(conversations.backups.backupWarning).toBe(true);
    expect(conversations.backups.backupFeedback).toContain("Restored backup.sqlite3");
    expect(conversations.backups.backupFeedback).toContain("Checking the restored data failed: bridge down. Relaunch");
    expect(recovery.recheckFailed).toBe(true);
  });

  it("locks restore when the data was replaced but reloading it failed (#254)", async () => {
    const conversations = history();
    vi.mocked(conversations.backups.restoreBackup).mockImplementation(async () => {
      conversations.backups.restoreReloadFailed = true;
      return null;
    });
    const recovery = new RecoveryState();

    await expect(recovery.restore(conversations, "manual")).resolves.toBeNull();
    expect(recovery.recheckFailed).toBe(true);
    expect(storage.getStorageRecoveryStatus).not.toHaveBeenCalled();
  });

  it("leaves restore enabled when the restore stopped before replacing data", async () => {
    const conversations = history();
    vi.mocked(conversations.backups.restoreBackup).mockResolvedValue(null);
    const recovery = new RecoveryState();

    await expect(recovery.restore(conversations, "manual")).resolves.toBeNull();
    expect(recovery.recheckFailed).toBe(false);
  });
});

describe("RecoveryState.recheckAfterFailedRestore", () => {
  const ROLLBACK_FAILED =
    "Bottie could not restore the local data backup, and could not put your previous data back. " +
    "It is kept in the pre-restore safety copy; restore that file before using Bottie further.";

  /** The slice of ConversationState a failed restore leaves for the re-check to read. */
  function failedRestore(backupFeedback: string | null): ConversationState {
    return { backups: { backupFeedback, backupFailed: true } } as unknown as ConversationState;
  }

  beforeEach(() => {
    storage.getStorageRecoveryStatus.mockReset();
  });

  it("shows the recovery screen when the store is now paused (#274)", async () => {
    storage.getStorageRecoveryStatus.mockResolvedValue({
      state: "recovery_required",
      automaticBackupCount: 0,
      latestAutomaticBackupAtMs: null,
      interruptedRestoreCopyUnavailable: false,
    });
    const recovery = new RecoveryState();

    await recovery.recheckAfterFailedRestore(failedRestore(null));

    expect(recovery.status?.state).toBe("recovery_required");
    expect(recovery.startupError).toBeNull();
  });

  it("blocks the chat UI and shortcuts when the re-check fails (#280, #291)", async () => {
    storage.getStorageRecoveryStatus.mockResolvedValueOnce({
      state: "ready",
      automaticBackupCount: 0,
      latestAutomaticBackupAtMs: null,
      interruptedRestoreCopyUnavailable: false,
    });
    const recovery = new RecoveryState();
    await recovery.initialize();
    expect(recovery.isReady).toBe(true);
    storage.getStorageRecoveryStatus.mockRejectedValue(new Error("bridge down."));
    vi.spyOn(console, "warn").mockImplementation(() => {});

    await recovery.recheckAfterFailedRestore(failedRestore(ROLLBACK_FAILED));

    // The store may be paused, so it must no longer read as ready: null status shows StorageStartup.
    expect(recovery.status).toBeNull();
    expect(recovery.isReady).toBe(false);
    // The chat UI that showed the restore message is gone, so its instructions must reach the startup screen.
    expect(recovery.startupError).toBe(
      "bridge down after a failed restore (Bottie could not restore the local data backup, and could not put your " +
        "previous data back. It is kept in the pre-restore safety copy; restore that file before using Bottie further)",
    );
  });

  it("names only the re-check failure when the restore left no message", async () => {
    storage.getStorageRecoveryStatus.mockRejectedValue(new Error("bridge down."));
    vi.spyOn(console, "warn").mockImplementation(() => {});
    const recovery = new RecoveryState();

    await recovery.recheckAfterFailedRestore(failedRestore(null));

    expect(recovery.startupError).toBe("bridge down after a failed restore");
  });
});

describe("RecoveryState.isReady", () => {
  it("is false until the store reads as ready, so app shortcuts stay off behind the blocking screens (#288)", async () => {
    const recovery = new RecoveryState();
    expect(recovery.isReady).toBe(false);

    storage.getStorageRecoveryStatus.mockResolvedValue({
      state: "recovery_required",
      automaticBackupCount: 0,
      latestAutomaticBackupAtMs: null,
      interruptedRestoreCopyUnavailable: false,
    });
    await recovery.initialize();
    expect(recovery.isReady).toBe(false);

    storage.getStorageRecoveryStatus.mockResolvedValue({
      state: "ready",
      automaticBackupCount: 0,
      latestAutomaticBackupAtMs: null,
      interruptedRestoreCopyUnavailable: false,
    });
    await recovery.initialize();
    expect(recovery.isReady).toBe(true);
  });
});

describe("RecoveryState.initialize", () => {
  beforeEach(() => {
    storage.getStorageRecoveryStatus.mockReset();
  });

  it("continues normal startup when the store reads as ready", async () => {
    storage.getStorageRecoveryStatus.mockResolvedValue({
      state: "ready",
      automaticBackupCount: 0,
      latestAutomaticBackupAtMs: null,
      interruptedRestoreCopyUnavailable: false,
    });
    const recovery = new RecoveryState();

    await expect(recovery.initialize()).resolves.toBe(true);
    expect(recovery.startupError).toBeNull();
  });

  it("blocks startup with a visible error when the status read fails, instead of assuming ready (#284)", async () => {
    storage.getStorageRecoveryStatus.mockRejectedValue(new Error("bridge down."));
    vi.spyOn(console, "warn").mockImplementation(() => {});
    const recovery = new RecoveryState();

    await expect(recovery.initialize()).resolves.toBe(false);
    expect(recovery.status).toBeNull();
    expect(recovery.startupError).toBe("bridge down");
  });
});
