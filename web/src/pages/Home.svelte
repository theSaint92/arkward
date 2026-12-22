<script lang="ts">
  import { loginUrl, myRosters, rosterPath, type Me, type MyRoster } from '../lib/api';
  import { n, when } from '../lib/format';

  let { user }: { user: Me | null | undefined } = $props();
  let rosters = $state<MyRoster[] | null>(null);

  $effect(() => {
    if (user) myRosters().then((r) => (rosters = r));
  });

  const DOWNLOAD = 'https://github.com/theSaint92/arkward/releases/latest/download/arkward-companion-setup.exe';
</script>

<section class="hero">
  <h1>Your Lost Ark achievements, without typing them in</h1>
  <p class="muted">
    Arkward Companion reads your achievement list when you log in to a character and uploads it to
    arkward.lol, for the rosters you choose. It only listens to LOA Logs' traffic and never touches the game.
  </p>
  <div class="actions">
    <a class="btn gold" href={DOWNLOAD}>Download Arkward Companion</a>
    <a class="btn" href="/leaderboard">See the leaderboard</a>
    {#if user === null}<a class="btn" href={loginUrl('/')}>Log in with Discord</a>{/if}
  </div>
</section>

{#if user}
  <section class="mine">
    <h2>Your rosters</h2>
    {#if rosters === null}
      <p class="muted">Loading…</p>
    {:else if rosters.length === 0}
      <div class="card">
        <p>No rosters yet. Install Arkward Companion, link it to your account, then log in to a character.</p>
      </div>
    {:else}
      <div class="grid">
        {#each rosters as r (r.id)}
          <a class="card roster" href={rosterPath(r)}>
            <b>{r.characters.slice(0, 3).join(', ') || `Roster ${r.id}`}{r.characters.length > 3 ? ` +${r.characters.length - 3}` : ''}</b>
            <span class="muted small">{n(r.completed_steps)} completed steps · updated {when(r.last_upload_at)}</span>
          </a>
        {/each}
      </div>
    {/if}
  </section>
{/if}

<section class="how">
  <h2>How it works</h2>
  <ol>
    <li><b>Install</b> Arkward Companion and Npcap (the capture driver Wireshark uses). Keep LOA Logs running as usual.</li>
    <li><b>Link</b> the app to your arkward.lol account: it shows a code, you approve it here.</li>
    <li><b>Log in</b> to a character. The app asks once per roster whether to upload it.</li>
  </ol>
</section>

<style>
  .hero { display: grid; gap: 14px; max-width: 720px; padding: 24px 0 36px; }
  .hero h1 { font-size: clamp(26px, 4vw, 36px); }
  .actions { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 6px; }
  .mine, .how { display: grid; gap: 14px; margin-bottom: 32px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(280px, 1fr)); gap: 12px; }
  .roster { display: grid; gap: 4px; color: var(--text); text-decoration: none; }
  .roster:hover { border-color: var(--gold); }
  ol { margin: 0; padding-left: 20px; display: grid; gap: 8px; color: var(--soft); }
</style>
