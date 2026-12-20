<script lang="ts">
  import { onMount } from 'svelte';
  import { getStatus, type Status } from './lib/status';

  let status = $state<Status | null>(null);
  let error = $state<string | null>(null);
  let loaded = $state(false);

  onMount(async () => {
    try {
      status = await getStatus();
    } catch (e) {
      error = String(e);
    } finally {
      loaded = true;
    }
  });
</script>

<main>
  <header>
    <h1>Arkward <span>Companion</span></h1>
    {#if status}<span class="version">v{status.app_version}</span>{/if}
  </header>

  <section class="card">
    <h2>Sync status</h2>
    {#if !loaded}
      <p class="muted">Loading…</p>
    {:else if error}
      <p class="warn">Couldn't read the status: {error}</p>
    {:else if status}
      <p class="state"><span class="dot"></span>{status.label}</p>
      <p class="muted">
        Arkward reads your achievements from LOA Logs when you log in to a character. Start LOA Logs before the game
        (it listens on port {status.nineveh_port}).
      </p>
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
  .dot { width: 10px; height: 10px; border-radius: 50%; background: var(--warn); flex: none; }
  .muted { color: var(--muted); font-size: 13px; }
  .warn { color: var(--warn); }
  footer { text-align: center; }
</style>
