import { render } from "svelte/server";
import { describe, expect, it, vi } from "vitest";

import StorageRecovery from "./StorageRecovery.svelte";

describe("StorageRecovery", () => {
  it("announces recovery work and failures without changing recovery policy", () => {
    const restoring = render(StorageRecovery, {
      props: {
        automaticBackupCount: 1,
        latestAutomaticBackupAtMs: 1_777_000_000_000,
        isRestoring: true,
        feedback: "Restoring the selected local backup.",
        failed: false,
        onrestoreautomatic: vi.fn(),
        onrestoremanual: vi.fn(),
      },
    }).body;
    const failed = render(StorageRecovery, {
      props: {
        automaticBackupCount: 0,
        latestAutomaticBackupAtMs: null,
        isRestoring: false,
        feedback: "The selected backup could not be restored.",
        failed: true,
        onrestoreautomatic: vi.fn(),
        onrestoremanual: vi.fn(),
      },
    }).body;

    expect(restoring).toContain('aria-busy="true"');
    expect(restoring).toContain('role="status"');
    expect(failed).toContain('role="alert"');
  });

  it("shows a restore warning in the warning style (#235)", () => {
    const warned = render(StorageRecovery, {
      props: {
        automaticBackupCount: 1,
        latestAutomaticBackupAtMs: 1_777_000_000_000,
        isRestoring: false,
        feedback: "Restored backup · 1 missing file left out",
        failed: false,
        warning: true,
        onrestoreautomatic: vi.fn(),
        onrestoremanual: vi.fn(),
      },
    }).body;

    expect(warned).toMatch(/class="[^"]*\bwarning\b[^"]*"/);
    expect(warned).toContain('role="status"');
  });

  it("turns restore off once a restore replaced the data but could not confirm it (#235)", () => {
    const locked = render(StorageRecovery, {
      props: {
        automaticBackupCount: 1,
        latestAutomaticBackupAtMs: 1_777_000_000_000,
        isRestoring: false,
        feedback: "Restored backup · Checking the restored data failed",
        failed: false,
        warning: true,
        locked: true,
        onrestoreautomatic: vi.fn(),
        onrestoremanual: vi.fn(),
      },
    }).body;

    expect(locked.match(/<button[^>]*disabled/g)).toHaveLength(2);
  });

  it("says when an unfinished restore's safety copy cannot be offered (#287)", () => {
    const props = {
      automaticBackupCount: 1,
      latestAutomaticBackupAtMs: 1_777_000_000_000,
      isRestoring: false,
      feedback: null,
      failed: false,
      onrestoreautomatic: vi.fn(),
      onrestoremanual: vi.fn(),
    };

    const missing = render(StorageRecovery, { props: { ...props, interruptedRestoreCopyUnavailable: true } }).body;
    const usual = render(StorageRecovery, { props }).body;

    expect(missing).toContain("A restore may not have finished");
    expect(missing).toContain("may be older");
    expect(usual).not.toContain("A restore may not have finished");
  });
});
