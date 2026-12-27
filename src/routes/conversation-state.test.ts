import { describe, expect, it, vi } from "vitest";

import type { StoredConversation } from "#lib/storage.ts";

import { ConversationState } from "./conversation-state.svelte";

const storage = vi.hoisted(() => ({
  loadConversation: vi.fn(),
  clearLastOpenConversation: vi.fn(),
  deleteConversation: vi.fn(),
  setConversationArchived: vi.fn(),
  listConversations: vi.fn(),
  loadLastOpenConversation: vi.fn(),
  backupConversationStore: vi.fn(),
  restoreConversationStore: vi.fn(),
  restoreLatestAutomaticBackup: vi.fn(),
}));

vi.mock("#lib/storage.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("#lib/storage.ts")>()),
  ...storage,
}));

/** Builds the smallest stored conversation the state applies. */
function conversation(id: string): StoredConversation {
  return { id, branches: [], currentBranchId: null, attachments: [], messages: [] } as unknown as StoredConversation;
}

describe("ConversationState.open", () => {
  it("keeps the newer selection when an older load resolves last", async () => {
    const pending = new Map<string, (value: StoredConversation) => void>();
    storage.loadConversation.mockImplementation(
      (id: string) => new Promise<StoredConversation>((resolve) => pending.set(id, resolve)),
    );
    const state = new ConversationState();

    const openA = state.open("a");
    const openB = state.open("b");
    pending.get("b")?.(conversation("b"));
    expect(await openB).toEqual([]);
    pending.get("a")?.(conversation("a"));

    expect(await openA).toBeNull();
    expect(state.activeConversationId).toBe("b");
  });

  it("keeps a new chat blank when an earlier load resolves after it", async () => {
    let resolveA: (value: StoredConversation) => void = () => {};
    storage.loadConversation.mockImplementation(
      () => new Promise<StoredConversation>((resolve) => (resolveA = resolve)),
    );
    storage.clearLastOpenConversation.mockResolvedValue(undefined);
    const state = new ConversationState();

    const openA = state.open("a");
    await state.startNew();
    resolveA(conversation("a"));

    expect(await openA).toBeNull();
    expect(state.activeConversationId).toBeNull();
  });
});

describe("ConversationState.openSearchResult", () => {
  it("does not report a superseded load's failure over a newer selection", async () => {
    let rejectA: (error: unknown) => void = () => {};
    storage.loadConversation
      .mockImplementationOnce(() => new Promise<StoredConversation>((_, reject) => (rejectA = reject)))
      .mockResolvedValueOnce(conversation("b"));
    const state = new ConversationState();

    const openA = state.openSearchResult({ conversationId: "a", branchId: null } as never);
    expect(await state.open("b")).toEqual([]);
    rejectA(new Error("load failed"));

    expect(await openA).toBeNull();
    expect(state.storageError).toBeNull();
    expect(state.activeConversationId).toBe("b");
  });
});

describe("closing the active conversation", () => {
  it.each([
    ["delete", (state: ConversationState) => state.delete("a")],
    ["archive", (state: ConversationState) => state.setArchived("a", true)],
  ])("%s discards a reload of it that resolves afterwards", async (_name, close) => {
    storage.loadConversation.mockResolvedValueOnce(conversation("a"));
    storage.deleteConversation.mockResolvedValue(undefined);
    storage.setConversationArchived.mockResolvedValue(undefined);
    storage.listConversations.mockResolvedValue([]);
    const state = new ConversationState();
    await state.open("a");

    let resolveReload: (value: StoredConversation) => void = () => {};
    storage.loadConversation.mockImplementationOnce(
      () => new Promise<StoredConversation>((resolve) => (resolveReload = resolve)),
    );
    const reload = state.open("a");
    expect(await close(state)).toBe(true);
    resolveReload(conversation("a"));

    expect(await reload).toBeNull();
    expect(state.activeConversationId).toBeNull();
  });

  it.each([
    ["delete", (state: ConversationState) => state.delete("a")],
    ["archive", (state: ConversationState) => state.setArchived("a", true)],
  ])("%s keeps a load of another conversation that resolves afterwards", async (_name, close) => {
    storage.loadConversation.mockResolvedValueOnce(conversation("a"));
    storage.deleteConversation.mockResolvedValue(undefined);
    storage.setConversationArchived.mockResolvedValue(undefined);
    storage.listConversations.mockResolvedValue([]);
    const state = new ConversationState();
    await state.open("a");

    let resolveB: (value: StoredConversation) => void = () => {};
    storage.loadConversation.mockImplementationOnce(
      () => new Promise<StoredConversation>((resolve) => (resolveB = resolve)),
    );
    const openB = state.open("b");
    expect(await close(state)).toBe(true);
    resolveB(conversation("b"));

    expect(await openB).toEqual([]);
    expect(state.activeConversationId).toBe("b");
  });
});

describe("ConversationState.restoreBackup", () => {
  it.each([
    ["manual", storage.restoreConversationStore],
    ["automatic", storage.restoreLatestAutomaticBackup],
  ] as const)("asks for a restart after a %s restore when background work stopped", async (source, restore) => {
    restore.mockResolvedValue({
      status: "restored",
      fileName: "backup.sqlite3",
      preservedCopyName: "preserved.sqlite3",
      missingFiles: 0,
      missingFilesUnchecked: false,
      backgroundWorkStopped: true,
      safetyCopyMissingFiles: 0,
      safetyCopyDamagedFiles: 0,
      recoveryMarkerLeft: false,
    });
    storage.listConversations.mockResolvedValue([]);
    storage.loadLastOpenConversation.mockResolvedValue(null);
    const state = new ConversationState();

    expect(await state.backups.restoreBackup(source)).toEqual([]);

    expect(state.backups.backupFailed).toBe(false);
    expect(state.backups.backupWarning).toBe(true);
    expect(state.backups.backupFeedback).toBe(
      "Restored backup.sqlite3 · preserved current data as preserved.sqlite3 · Restart Bottie to finish processing restored data",
    );
  });

  it("warns that the next launch asks for recovery again when the recovery marker stayed", async () => {
    storage.restoreLatestAutomaticBackup.mockResolvedValue({
      status: "restored",
      fileName: "latest verified backup",
      preservedCopyName: "bottie-damaged-data",
      missingFiles: 0,
      missingFilesUnchecked: false,
      backgroundWorkStopped: false,
      safetyCopyMissingFiles: 0,
      safetyCopyDamagedFiles: 0,
      recoveryMarkerLeft: true,
    });
    storage.listConversations.mockResolvedValue([]);
    storage.loadLastOpenConversation.mockResolvedValue(null);
    const state = new ConversationState();

    await state.backups.restoreBackup("automatic");

    expect(state.backups.backupWarning).toBe(true);
    expect(state.backups.backupFeedback).toContain("ask for recovery again at the next launch");
  });

  it("marks a clean restore as neither failed nor a warning", async () => {
    storage.restoreConversationStore.mockResolvedValue({
      status: "restored",
      fileName: "backup.sqlite3",
      preservedCopyName: "preserved.sqlite3",
      missingFiles: 0,
      missingFilesUnchecked: false,
      backgroundWorkStopped: false,
      safetyCopyMissingFiles: 0,
      safetyCopyDamagedFiles: 0,
      recoveryMarkerLeft: false,
    });
    storage.listConversations.mockResolvedValue([]);
    storage.loadLastOpenConversation.mockResolvedValue(null);
    const state = new ConversationState();

    await state.backups.restoreBackup();

    expect(state.backups.backupFailed).toBe(false);
    expect(state.backups.backupWarning).toBe(false);
  });

  // Each count alone must raise the warning, so a check on just one of them fails here.
  it.each([
    [2, 0],
    [0, 2],
  ])("warns when the safety copy left out %i missing and %i damaged files", async (missing, damaged) => {
    storage.restoreConversationStore.mockResolvedValue({
      status: "restored",
      fileName: "backup.sqlite3",
      preservedCopyName: "preserved.sqlite3",
      missingFiles: 0,
      missingFilesUnchecked: false,
      backgroundWorkStopped: false,
      safetyCopyMissingFiles: missing,
      safetyCopyDamagedFiles: damaged,
      recoveryMarkerLeft: false,
    });
    storage.listConversations.mockResolvedValue([]);
    storage.loadLastOpenConversation.mockResolvedValue(null);
    const state = new ConversationState();

    await state.backups.restoreBackup();

    // Rolling back to the safety copy would lose these files, so the user must hear of them (#269).
    expect(state.backups.backupFailed).toBe(false);
    expect(state.backups.backupWarning).toBe(true);
    expect(state.backups.backupFeedback).toBe(
      "Restored backup.sqlite3 · preserved current data as preserved.sqlite3 · 2 missing or damaged attachment or image files not included in the safety copy; see Recent diagnostics in Settings",
    );
  });

  it("warns when the restored data's missing files could not be checked", async () => {
    storage.restoreConversationStore.mockResolvedValue({
      status: "restored",
      fileName: "backup.sqlite3",
      preservedCopyName: "preserved.sqlite3",
      missingFiles: 0,
      missingFilesUnchecked: true,
      backgroundWorkStopped: false,
      safetyCopyMissingFiles: 0,
      safetyCopyDamagedFiles: 0,
      recoveryMarkerLeft: false,
    });
    storage.listConversations.mockResolvedValue([]);
    storage.loadLastOpenConversation.mockResolvedValue(null);
    const state = new ConversationState();

    await state.backups.restoreBackup();

    expect(state.backups.backupFailed).toBe(false);
    expect(state.backups.backupWarning).toBe(true);
    expect(state.backups.backupFeedback).toBe(
      "Restored backup.sqlite3 · preserved current data as preserved.sqlite3 · Missing attachment or image files could not be checked; see Recent diagnostics in Settings",
    );
  });

  it("keeps the preserved copy's name when reloading the restored data fails", async () => {
    storage.restoreConversationStore.mockResolvedValue({
      status: "restored",
      fileName: "backup.sqlite3",
      preservedCopyName: "preserved.sqlite3",
      missingFiles: 0,
      missingFilesUnchecked: false,
      backgroundWorkStopped: false,
      safetyCopyMissingFiles: 0,
      safetyCopyDamagedFiles: 0,
      recoveryMarkerLeft: false,
    });
    storage.listConversations.mockRejectedValue({ code: "storage_unavailable", message: "Storage is unavailable." });
    storage.loadLastOpenConversation.mockResolvedValue(null);
    const state = new ConversationState();
    // The pre-restore conversation may not exist in the restored data, so none of it may stay selected (#260).
    state.activeConversationId = "pre-restore";
    state.currentBranchId = "pre-restore-branch";
    // Seeded so the assertions below fail if the fix stops clearing them; a failed reload never sets them.
    state.conversations = [{ id: "pre-restore" } as never];
    state.branches = [{ id: "pre-restore-branch" } as never];
    state.conversationAttachments = [{ id: "pre-restore-attachment" } as never];
    state.searchQuery = "pre-restore query";
    state.searchResults = [{ conversationId: "pre-restore" } as never];

    expect(await state.backups.restoreBackup()).toBeNull();

    expect(state.searchQuery).toBe("");
    expect(state.searchResults).toEqual([]);

    expect(state.activeConversationId).toBeNull();
    expect(state.currentBranchId).toBeNull();
    expect(state.branches).toEqual([]);
    expect(state.conversations).toEqual([]);
    expect(state.conversationAttachments).toEqual([]);
    expect(state.backups.backupFailed).toBe(false);
    expect(state.backups.backupWarning).toBe(true);
    expect(state.storageError).not.toBeNull();
    expect(state.backups.restoreReloadFailed).toBe(true);
    expect(state.backups.backupFeedback).toBe(
      `Restored backup.sqlite3 · preserved current data as preserved.sqlite3 · Reloading the restored data failed: Storage is unavailable. Relaunch Bottie to check again.`,
    );
  });

  it("drops the previous conversation's export feedback when a new chat starts", async () => {
    const state = new ConversationState();
    state.backups.exportFeedback = "Export failed: disk full.";
    state.backups.exportFailed = true;

    await state.startNew();

    expect(state.backups.exportFeedback).toBeNull();
    expect(state.backups.exportFailed).toBe(false);
  });

  it("does not carry an earlier failed reload into a restore that never ran", async () => {
    const state = new ConversationState();
    state.backups.restoreReloadFailed = true;
    state.isManaging = true;

    expect(await state.backups.restoreBackup()).toBeNull();

    // PageState clears the view whenever this flag is set, so a stale true would wipe a live conversation.
    expect(state.backups.restoreReloadFailed).toBe(false);
  });

  it("ends a raw reload error with one period before the relaunch hint", async () => {
    storage.restoreConversationStore.mockResolvedValue({
      status: "restored",
      fileName: "backup.sqlite3",
      preservedCopyName: "preserved.sqlite3",
      missingFiles: 0,
      missingFilesUnchecked: false,
      backgroundWorkStopped: false,
      safetyCopyMissingFiles: 0,
      safetyCopyDamagedFiles: 0,
      recoveryMarkerLeft: false,
    });
    storage.listConversations.mockRejectedValue(new Error("bridge down"));
    storage.loadLastOpenConversation.mockResolvedValue(null);
    const state = new ConversationState();

    expect(await state.backups.restoreBackup()).toBeNull();

    expect(state.backups.backupFeedback).toContain("Reloading the restored data failed: bridge down. Relaunch Bottie");
  });

  it("clears the reload-failure flag when a later restore is cancelled before replacing data", async () => {
    storage.restoreConversationStore.mockResolvedValue({ status: "cancelled" });
    const state = new ConversationState();
    state.backups.restoreReloadFailed = true;

    expect(await state.backups.restoreBackup()).toBeNull();

    expect(state.backups.restoreReloadFailed).toBe(false);
  });
});

describe("ConversationState.backup", () => {
  it.each([
    [2, 0, true],
    [0, 1, true],
    [0, 0, false],
  ])(
    "marks a backup with %i missing and %i damaged file(s) as warning=%s, never failed",
    async (missingFiles, damagedFiles, warning) => {
      storage.backupConversationStore.mockResolvedValue({
        status: "saved",
        fileName: "backup.sqlite3",
        missingFiles,
        damagedFiles,
      });
      const state = new ConversationState();

      await state.backups.backup();

      expect(state.backups.backupFailed).toBe(false);
      expect(state.backups.backupWarning).toBe(warning);
    },
  );

  it("names damaged files apart from missing ones in the backup note", async () => {
    storage.backupConversationStore.mockResolvedValue({
      status: "saved",
      fileName: "backup.sqlite3",
      missingFiles: 1,
      damagedFiles: 2,
    });
    const state = new ConversationState();

    await state.backups.backup();

    expect(state.backups.backupFeedback).toBe(
      "Backed up backup.sqlite3 · 1 missing attachment or image file not included" +
        " · 2 damaged attachment or image files not included; see Recent diagnostics in Settings",
    );
  });
});
