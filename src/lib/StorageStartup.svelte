<script lang="ts">
  type Props = {
    /** Why the startup status read failed, or null while it is still running. */
    error: string | null;
  };

  let { error }: Props = $props();
</script>

<!-- A failed check blocks startup (#284): the store may be paused, so the chat UI would only show failing commands. -->
{#if error === null}
  <main class="storage-startup" aria-label="Checking local data">Checking local data…</main>
{:else}
  <main class="storage-startup" aria-label="Local data check failed">
    <p role="alert">
      Bottie could not check its local data: {error}. Chat stays closed until the check works. If checking again keeps
      failing, quit and reopen Bottie.
    </p>
    <!-- Reloading reruns the whole startup, including this check. -->
    <button type="button" onclick={() => location.reload()}>Check again</button>
  </main>
{/if}
