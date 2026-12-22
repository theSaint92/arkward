<script lang="ts">
  import { onMount } from 'svelte';
  import { cloudAction, getStatus, onStatus, openLink, panelAction, type RosterView, type Status, type SyncState } from './lib/status';

  let status = $state<Status | null>(null);
  let error = $state<string | null>(null);
  let menuOpen = $state(false);
  /** The list of rosters the player said no to, opened from the More menu. */
  let showSkipped = $state(false);

  const fmt = new Intl.NumberFormat();
  const clock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });

  const chips: Record<SyncState, { text: string; color: string }> = {
    connected: { text: 'Live', color: 'var(--ok)' },
    waiting_for_loa_logs: { text: 'Waiting', color: 'var(--idle)' },
    npcap_missing: { text: 'Setup needed', color: 'var(--warn)' },
    capture_failed: { text: 'Problem', color: 'var(--warn)' }
  };

  function readAt(ms: number): string {
    const d = new Date(ms);
    const today = new Date().toDateString() === d.toDateString();
    return today ? `today at ${clock.format(d)}` : `${day.format(d)}, ${clock.format(d)}`;
  }

  const chip = $derived(status ? chips[status.state] : { text: '…', color: 'var(--idle)' });
  const sync = $derived(status?.last_sync ?? null);
  const cloud = $derived(status?.cloud ?? null);

  const uploading = $derived(cloud?.rosters.filter((r) => r.choice === 'connected') ?? []);
  const skipped = $derived(cloud?.rosters.filter((r) => r.choice === 'declined') ?? []);

  function rosterName(r: RosterView): string {
    const who = r.main ?? r.character;
    return who ? `${who}'s roster` : `${fmt.format(r.completed_steps)} steps`;
  }

  function uploadLine(r: RosterView): string {
    if (r.waiting) return 'Waiting to upload';
    if (r.last_upload_ms) return `Uploaded ${readAt(r.last_upload_ms)}`;
    return 'Uploads at the next login';
  }

  function roster(action: 'connect' | 'decline', key: string) {
    void cloudAction(action, key);
  }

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
      }
    })();
    return () => {
      gone = true;
      stop?.();
    };
  });

  function act(action: 'update' | 'quit' | 'logs' | 'unpair' | 'skipped') {
    menuOpen = false;
    if (action === 'unpair') void cloudAction('unpair');
    else if (action === 'skipped') showSkipped = !showSkipped;
    else void panelAction(action);
  }
</script>

<main>
  <!-- The header is the title bar: drag it to move the window. -->
  <header data-tauri-drag-region>
    <svg width="26" height="26" viewBox="0 0 32 32" aria-hidden="true">
      <path d="M5 20h22l-3.5 6h-15z" fill="#d9b45a" /><path d="M16 4v14H7z" fill="#e8cf8c" /><path
        d="M17 7l7 11h-7z"
        fill="#b8913f"
      />
    </svg>
    <h1 data-tauri-drag-region>Arkward Companion</h1>
    <span class="chip" data-tauri-drag-region><span class="dot" style:background={chip.color}></span>{chip.text}</span>
    <button class="title" title="Minimise to tray" aria-label="Minimise to tray" onclick={() => panelAction('hide')}>
      <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M1 6h10" stroke="currentColor" stroke-width="1.4" /></svg>
    </button>
    <button class="title close" title="Quit Arkward Companion" aria-label="Quit Arkward Companion" onclick={() => panelAction('quit')}>
      <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M1.5 1.5l9 9M10.5 1.5l-9 9" stroke="currentColor" stroke-width="1.4" /></svg>
    </button>
  </header>

  {#if error}
    <section class="card">
      <h2>Couldn't read the status</h2>
      <p>{error}</p>
    </section>
  {:else if !status}
    <section class="card"><p>Running in a browser: the status is only available inside Arkward Companion.</p></section>
  {:else if status.state === 'connected' && sync}
    <section class="card">
      <p class="small">Read on this PC: {sync.character ?? 'last login'}, {readAt(sync.at_ms)}</p>
      <div class="stats">
        <div><b>{fmt.format(sync.completed_steps)}</b><span>Completed steps</span></div>
        <div><b>{fmt.format(sync.achievements)}</b><span>Achievements</span></div>
        <div><b>{fmt.format(sync.in_progress)}</b><span>In progress</span></div>
      </div>
    </section>
    <p class="note">{status.detail}</p>
  {:else}
    <section class="card">
      <h2>{status.label}</h2>
      <p>{status.detail}</p>
      {#if status.state === 'npcap_missing'}
        <button class="gold" onclick={() => openLink('npcap')}>Download Npcap</button>
      {/if}
      {#if sync}
        <p class="small">Last read: {fmt.format(sync.completed_steps)} steps, {readAt(sync.at_ms)}</p>
      {/if}
    </section>
  {/if}

  {#if cloud}
    {#if cloud.ask}
      <section class="card ask">
        <h2>New roster detected: {rosterName(cloud.ask)}</h2>
        <p>Should its data be uploaded to arkward.lol? Nothing of it is sent until you say yes.</p>
        <div class="row">
          <button class="gold" onclick={() => roster('connect', cloud.ask!.key)}>Upload</button>
          <button class="quiet" onclick={() => roster('decline', cloud.ask!.key)}>Not this roster</button>
        </div>
      </section>
    {:else if !cloud.paired}
      <section class="card">
        {#if cloud.pairing_code}
          <p>Approve this code in your browser:</p>
          <div class="code">{cloud.pairing_code}</div>
          <button class="link" onclick={() => cloudAction('cancel')}>Cancel</button>
        {:else}
          <p>Link this PC to your arkward.lol account to see your achievements there. You choose which rosters are uploaded.</p>
          <button class="gold" onclick={() => cloudAction('pair')}>Link to arkward.lol</button>
        {/if}
      </section>
    {/if}

    {#if cloud.paired}
      <p class="small">Linked to arkward.lol{cloud.account ? ` as ${cloud.account}` : ''}</p>
      {#if uploading.length}
        <ul class="rosters">
          {#each uploading as r (r.key)}
            <li>
              <span>
                <b>{rosterName(r)}</b>
                <small>{uploadLine(r)}</small>
                {#if r.note}<small class="note">{r.note}</small>{/if}
              </span>
              {#if r.on_site}<button class="quiet small-btn" onclick={() => openLink(`roster:${r.key}`)}>Open</button>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    {/if}

    {#if showSkipped}
      <section class="card">
        <h2>Skipped rosters</h2>
        {#if skipped.length}
          <p>Rosters you chose not to upload. Nothing of them is sent.</p>
          <ul class="rosters">
            {#each skipped as r (r.key)}
              <li>
                <span><b>{rosterName(r)}</b><small>Not uploaded</small></span>
                <button class="quiet small-btn" onclick={() => roster('connect', r.key)}>Upload this roster</button>
              </li>
            {/each}
          </ul>
        {:else}
          <p>None. Every roster you were asked about is uploaded.</p>
        {/if}
        <button class="link" onclick={() => (showSkipped = false)}>Close</button>
      </section>
    {/if}

    {#if cloud.problem}
      <p class="update">{cloud.problem}</p>
    {/if}
  {/if}

  {#if status?.update_ready}
    <p class="update">
      Update to v{status.update_ready} is ready.{#if cloud?.problem} It may fix the problem above.{/if} It installs
      once the game is closed.
      <button class="link" onclick={() => act('update')}>Install now</button>
    </p>
  {/if}

  <footer>
    <button class="gold wide" onclick={() => openLink('site')}>See all on arkward.lol</button>
    <div class="more">
      <button
        class="square"
        aria-label="More"
        aria-expanded={menuOpen}
        onclick={() => (menuOpen = !menuOpen)}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"
          ><circle cx="5" cy="12" r="1.6" /><circle cx="12" cy="12" r="1.6" /><circle cx="19" cy="12" r="1.6" /></svg
        >
      </button>
      {#if menuOpen}
        <div class="menu" role="menu">
          <button role="menuitem" onclick={() => act('update')}>Check for updates</button>
          <button role="menuitem" onclick={() => act('logs')}>Open log folder</button>
          {#if cloud?.paired}
            <button role="menuitem" onclick={() => act('skipped')}>Skipped rosters{skipped.length ? ` (${skipped.length})` : ''}</button>
            <button role="menuitem" onclick={() => act('unpair')}>Unlink this PC from arkward.lol</button>
          {/if}
          <button role="menuitem" onclick={() => act('quit')}>Quit Arkward Companion</button>
          <p>v{status?.app_version ?? ''} · only listens, never touches the game</p>
        </div>
      {/if}
    </div>
  </footer>
</main>

<style>
  main { height: 100%; overflow-y: auto; padding: 16px; display: flex; flex-direction: column; gap: 14px; border: 1px solid var(--edge); }
  header { display: flex; align-items: center; gap: 10px; margin: -16px -16px 0 -16px; padding: 12px 8px 0 16px; }
  header > svg { pointer-events: none; }
  .title { width: 30px; height: 28px; border: 0; border-radius: 4px; background: transparent; color: #b4b8be; display: grid; place-items: center; }
  .title:hover { background: var(--card); color: #fff; }
  .title.close:hover { background: #c42b1c; }
  h1 { flex: 1; min-width: 0; margin: 0; font-size: 15px; font-weight: 600; }
  h2 { margin: 0; font-size: 17px; font-weight: 700; line-height: 1.25; }
  p { margin: 0; }
  .chip { display: flex; align-items: center; gap: 6px; padding: 5px 10px; border-radius: 999px; background: var(--card); font-size: 12px; font-weight: 600; color: #d7d9dd; }
  .dot { width: 8px; height: 8px; border-radius: 50%; }
  .card { background: var(--card); border-radius: 8px; padding: 14px; display: flex; flex-direction: column; gap: 8px; align-items: flex-start; }
  .card p { color: #b4b8be; font-size: 13px; }
  .card .small, .small { font-size: 12px; color: var(--muted); }
  .stats { width: 100%; display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 8px; }
  .stats div { background: var(--panel); border-radius: 6px; padding: 10px; display: flex; flex-direction: column; }
  .stats b { font-size: 20px; font-weight: 700; }
  .stats span { font-size: 12px; color: var(--muted); }
  .note { font-size: 12px; color: var(--muted); }
  .update { font-size: 12px; color: var(--gold-text); }
  footer { margin-top: auto; display: flex; gap: 8px; }
  .gold { border: 0; border-radius: 6px; background: var(--gold); color: #1b1b1d; font-weight: 600; padding: 9px 14px; font-size: 13px; }
  .gold:hover { background: #e3c27a; }
  .wide { flex: 1; padding: 11px 0; font-size: 14px; }
  .square { width: 44px; height: 100%; min-height: 42px; border-radius: 6px; border: 1px solid #44464c; background: transparent; display: grid; place-items: center; }
  .square:hover { background: var(--card); }
  .ask { border: 1px solid var(--gold); }
  .row { display: flex; gap: 8px; }
  .quiet { border: 1px solid #44464c; border-radius: 6px; background: transparent; padding: 8px 12px; font-size: 13px; }
  .quiet:hover { background: var(--panel); }
  .code { font: 600 26px/1.2 ui-monospace, Consolas, monospace; letter-spacing: 3px; color: var(--gold-text); }
  .rosters { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .rosters li { display: flex; align-items: center; gap: 6px; background: var(--card); border-radius: 6px; padding: 8px 10px; }
  .rosters span { flex: 1; min-width: 0; display: flex; flex-direction: column; font-size: 13px; }
  .rosters small { color: var(--muted); font-size: 12px; }
  .rosters small.note { color: var(--ok); }
  .small-btn { padding: 5px 9px; font-size: 12px; }
  .link { border: 0; background: none; color: var(--gold-text); text-decoration: underline; padding: 0; font-size: 12px; }
  .more { position: relative; }
  .menu { position: absolute; right: 0; bottom: calc(100% + 6px); width: 250px; background: var(--card); border: 1px solid var(--edge); border-radius: 8px; padding: 6px; display: flex; flex-direction: column; box-shadow: 0 10px 24px rgba(0, 0, 0, 0.4); }
  .menu button { text-align: left; border: 0; background: none; padding: 9px 10px; border-radius: 6px; font-size: 13px; }
  .menu button:hover { background: #34363b; }
  .menu p { padding: 6px 10px 4px; font-size: 12px; color: var(--muted); border-top: 1px solid var(--line); margin-top: 4px; }
</style>
