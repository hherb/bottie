<script lang="ts">
  import Icon from "$lib/Icon.svelte";

  type Props = {
    automaticBackupCount: number;
    latestAutomaticBackupAtMs: number | null;
    /** A restore did not finish and its safety copy cannot be used, so it is not among the points offered (#287). */
    interruptedRestoreCopyUnavailable?: boolean;
    isRestoring: boolean;
    feedback: string | null;
    failed: boolean;
    /** The restore went through but left something to check, such as missing files; shown in amber. */
    warning?: boolean;
    /** The data was replaced but not confirmed, so restore stays off until Bottie relaunches. */
    locked?: boolean;
    onrestoreautomatic: () => void;
    onrestoremanual: () => void;
  };

  let {
    automaticBackupCount,
    latestAutomaticBackupAtMs,
    interruptedRestoreCopyUnavailable = false,
    isRestoring,
    feedback,
    failed,
    warning = false,
    locked = false,
    onrestoreautomatic,
    onrestoremanual,
  }: Props = $props();

  /** Formats a native snapshot timestamp without revealing its application-private filename or directory. */
  function backupTime(timestampMs: number): string {
    return new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(timestampMs);
  }
</script>

<main class="recovery-screen" aria-busy={isRestoring}>
  <section class="recovery-card" aria-labelledby="recovery-title">
    <div class="recovery-mark"><Icon name="database" size={28} /></div>
    <p class="recovery-eyebrow">Local data paused</p>
    <h1 id="recovery-title">Bottie needs to recover its conversation store</h1>
    <p class="recovery-summary">
      SQLite reported that the local database is damaged, or an earlier restore did not finish. Conversation and
      generation actions are paused so Bottie does not change the data until a backup is restored.
    </p>

    {#if latestAutomaticBackupAtMs !== null}
      <div class="recovery-option preferred">
        <span class="recovery-option-icon"><Icon name="restore" size={19} /></span>
        <span>
          <strong>Latest verified backup</strong>
          <small>
            Verified snapshot from {backupTime(latestAutomaticBackupAtMs)} · {automaticBackupCount} recovery
            {automaticBackupCount === 1 ? " point" : " points"} available
          </small>
        </span>
        <button type="button" disabled={isRestoring || locked} onclick={onrestoreautomatic}>
          {isRestoring ? "Restoring…" : "Restore latest"}
        </button>
      </div>
    {:else}
      <div class="recovery-option unavailable">
        <span class="recovery-option-icon"><Icon name="database" size={19} /></span>
        <span>
          <strong>No verified backup found</strong>
          <small>Choose a manual Bottie backup to continue.</small>
        </span>
      </div>
    {/if}

    {#if interruptedRestoreCopyUnavailable}
      <p class="recovery-feedback warning" role="status">
        A restore may not have finished, and the copy of your data it saved first could not be found or checked, so it
        is not offered here. Any backup shown may be older than the data that restore replaced.
      </p>
    {/if}

    <button class="manual-recovery" type="button" disabled={isRestoring || locked} onclick={onrestoremanual}>
      Choose a manual backup…
    </button>

    <p class="recovery-policy">
      <Icon name="shield" size={15} />
      <span>
        Before replacement, Bottie keeps the damaged database files in app-private storage. Backup locations and local
        database paths never reach the WebView.
      </span>
    </p>
    {#if feedback}
      <p
        class:error={failed}
        class:warning={warning && !failed}
        class="recovery-feedback"
        role={failed ? "alert" : "status"}
      >
        {feedback}
      </p>
    {/if}
  </section>
</main>
