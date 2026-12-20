<script lang="ts">
  import { onMount } from 'svelte';
  import { getStatus, onStatus, type Status } from './lib/status';

  let status = $state<Status | null>(null);
  let error = $state<string | null>(null);
  let loaded = $state(false);

  const fmt = new Intl.NumberFormat();
  const time = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  onMount(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    (async () => {
      try {
        // Subscribe first so no change between the two calls is missed.
        const unlisten = await onStatus((s) => (status = s));
        if (gone) unlisten();
        else stop = unlisten;
        status = await getStatus();
      } catch (e) {
        error = String(e);
      } finally {
        loaded = true;
      }
    })();
    return () => {
      gone = true;
      stop?.();
    };
  });
</script>

<main>
  <header>
    <h1>Arkward <span>Companion</span></h1>
    {#if status}<span class="version">v{status.app_version}</span>{/if}
  </header>

  {#if status?.update_ready}
    <p class="update">
      Update to v{status.update_ready} is ready. It installs automatically once the game is closed, or now from the
      tray menu ("Restart to update").
    </p>
  {/if}

  <section class="card">
    <h2>Sync status</h2>
    {#if !loaded}
      <p class="muted">Loading…</p>
    {:else if error}
      <p class="warn">Couldn't read the status: {error}</p>
    {:else if status}
      <p class="state {status.state}"><span class="dot"></span>{status.label}</p>
      <p class="muted">{status.detail}</p>
      {#if status.last_sync}
        <dl class="sync">
          <div><dt>Completed steps</dt><dd>{fmt.format(status.last_sync.completed_steps)}</dd></div>
          <div><dt>Achievements</dt><dd>{fmt.format(status.last_sync.achievements)}</dd></div>
          <div><dt>In progress</dt><dd>{fmt.format(status.last_sync.in_progress)}</dd></div>
        </dl>
        <p class="muted">Last read {time.format(new Date(status.last_sync.at_ms))}. Uploading comes with pairing.</p>
      {/if}
    {:else}
      <p class="muted">Running in a browser: the tray app status is only available inside Arkward Companion.</p>
    {/if}
  </section>

  <section class="card">
    <h2>Account</h2>
    <p class="muted">Pairing with arkward.lol comes in a later version.</p>
  </section>

  <footer class="muted">Read-only: Arkward never changes, delays or drops game packets.</footer>
</main>

<style>
  main { padding: 20px; display: grid; gap: 14px; }
  header { display: flex; align-items: baseline; gap: 10px; }
  h1 { margin: 0; font-size: 26px; color: var(--accent); letter-spacing: 0.01em; }
  h1 span { color: var(--text); font-weight: 400; }
  h2 { margin: 0 0 6px; font-size: 15px; }
  .version { color: var(--muted); font-size: 13px; }
  .card { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 14px 16px; }
  .card p { margin: 6px 0 0; }
  .state { display: flex; align-items: center; gap: 8px; font-weight: 600; }
  .dot { width: 10px; height: 10px; border-radius: 50%; background: var(--muted); flex: none; }
  .state.connected .dot { background: var(--ok); box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 25%, transparent); }
  .state.refused .dot { background: var(--warn); }
  .sync { display: grid; grid-template-columns: repeat(3, 1fr); gap: 8px; margin: 12px 0 0; }
  .sync div { background: var(--bg); border: 1px solid var(--line); border-radius: 8px; padding: 8px 10px; }
  .sync dt { color: var(--muted); font-size: 12px; }
  .sync dd { margin: 2px 0 0; font-size: 18px; font-weight: 600; }
  .muted { color: var(--muted); font-size: 13px; }
  .warn { color: var(--warn); }
  footer { text-align: center; }
  .update { margin: 0; padding: 10px 14px; border-radius: 10px; font-size: 13px;
    background: color-mix(in srgb, var(--accent) 14%, var(--panel)); border: 1px solid var(--accent); }
</style>
