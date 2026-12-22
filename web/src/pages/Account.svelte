<script lang="ts">
  import { deleteRoster, devices, removeCharacter, logout, loginUrl, myRosters, removeDevice, rosterPath, rosterSettings, type Device, type Me, type MyRoster } from '../lib/api';
  import { n, when } from '../lib/format';
  import { go } from '../lib/router.svelte';

  let { user }: { user: Me | null | undefined } = $props();
  let pcs = $state<Device[] | null>(null);
  let rosters = $state<MyRoster[] | null>(null);
  let dangerOpen = $state(false);
  /** The roster being deleted and the text typed to confirm it. */
  let deleting = $state<MyRoster | null>(null);
  let typed = $state('');
  let message = $state<string | null>(null);

  async function load() {
    [pcs, rosters] = await Promise.all([devices(), myRosters()]);
  }
  $effect(() => {
    if (user) load();
  });

  const label = (r: MyRoster) => r.characters.slice(0, 3).join(', ') || `Roster ${r.id}`;
  /** To delete, the player types the roster's first character name (or its number). */
  const confirmWord = (r: MyRoster) => r.characters[0] ?? String(r.id);

  async function unpair(d: Device) {
    await removeDevice(d.id);
    message = `${d.name} was removed. It can't upload any more until it is linked again.`;
    await load();
  }

  async function confirmDelete() {
    if (!deleting) return;
    const r = deleting;
    await deleteRoster(r.id);
    deleting = null;
    typed = '';
    message = `${label(r)} was deleted from arkward.lol. If a PC still uploads this roster, it comes back at its next login.`;
    await load();
  }

  /** Two clicks to remove a character: the first arms the button. */
  let armed = $state<string | null>(null);
  async function dropCharacter(r: MyRoster, name: string) {
    const key = `${r.id}/${name}`;
    if (armed !== key) {
      armed = key;
      return;
    }
    armed = null;
    await removeCharacter(r.id, name);
    message = `${name} was taken off ${label(r)}. If the game lists it again, it comes back.`;
    await load();
  }

  /** The main shown on the leaderboard and first on the roster's page; "" = picked by uploads. */
  async function pickMain(r: MyRoster, name: string) {
    await rosterSettings(r.id, { main: name || null });
    message = name ? `${name} is now the main of this roster.` : `The main of this roster is picked by uploads again.`;
    await load();
  }
  async function setListed(r: MyRoster, listed: boolean) {
    await rosterSettings(r.id, { listed });
    message = listed ? `${label(r)} is on the leaderboard.` : `${label(r)} was taken off the leaderboard. Its page still opens by its link.`;
    await load();
  }

  async function signOut() {
    await logout();
    location.href = '/';
  }
</script>

{#if user === null}
  <section class="card"><h1>Your account</h1><p class="muted">Log in to see your PCs and rosters.</p><p><a class="btn gold" href={loginUrl('/account')}>Log in with Discord</a></p></section>
{:else if user}
  <h1>Your account</h1>
  {#if message}<p class="note" role="status">{message}</p>{/if}

  <section class="card">
    <div class="row"><h2>Profile</h2><button class="btn" onclick={signOut}>Log out</button></div>
    <p class="muted">Logged in with Discord as <b>{user.name}</b>.</p>
  </section>

  <section class="card">
    <h2>Your PCs</h2>
    <p class="muted small">PCs running Arkward Companion that may upload to your account. Removing one stops its uploads at once.</p>
    {#if pcs && pcs.length === 0}<p>No PCs yet. In Arkward Companion, click <b>Link to arkward.lol</b>.</p>{/if}
    <ul class="rows">
      {#each pcs ?? [] as d (d.id)}
        <li>
          <span><b>{d.name}</b><small class="muted">linked {when(d.paired_at)} · last upload {when(d.last_seen_at)}</small></span>
          <button class="btn" onclick={() => unpair(d)}>Remove</button>
        </li>
      {/each}
    </ul>
  </section>

  <section class="card">
    <h2>Your rosters</h2>
    {#if rosters && rosters.length === 0}<p class="muted">No rosters uploaded yet.</p>{/if}
    <ul class="rows">
      {#each rosters ?? [] as r (r.id)}
        <li class="stack">
          <div class="row">
            <span><a href={rosterPath(r)}><b>{label(r)}</b></a><small class="muted">{n(r.completed_steps)} completed steps · last upload {when(r.last_upload_at)}</small></span>
            <a class="btn" href={rosterPath(r)}>Open</a>
          </div>
          <div class="row settings">
            <label class="field">
              <span class="small muted">Main character</span>
              <select value={r.main_chosen ? (r.main ?? '') : ''} onchange={(e) => pickMain(r, e.currentTarget.value)}>
                <option value="">Picked by uploads{r.main && !r.main_chosen ? ` (${r.main})` : ''}</option>
                {#each [...r.characters].sort((a, b) => a.localeCompare(b)) as c (c)}<option value={c}>{c}</option>{/each}
              </select>
            </label>
            <label class="check">
              <input type="checkbox" checked={r.listed} onchange={(e) => setListed(r, e.currentTarget.checked)} />
              <span>Show on the <a href="/leaderboard">leaderboard</a></span>
            </label>
          </div>
        </li>
      {/each}
    </ul>
  </section>

  <section class="card danger">
    <button class="toggle" aria-expanded={dangerOpen} onclick={() => (dangerOpen = !dangerOpen)}>
      {dangerOpen ? '▾' : '▸'} Settings: delete data
    </button>
    {#if dangerOpen}
      <p class="muted small">
        Deleting a roster removes everything arkward.lol stores about it: its achievements, history and uploads.
        This can't be undone. To stop future uploads too, choose <b>Skipped rosters</b> in Arkward Companion, or remove the PC above.
      </p>
      <ul class="rows">
        {#each rosters ?? [] as r (r.id)}
          <li class="stack">
            <div class="row">
              <span><b>{label(r)}</b></span>
              <button class="btn danger" onclick={() => { deleting = r; typed = ''; }}>Delete roster…</button>
            </div>
            <p class="muted small">
              Characters stay on a roster until you take them off here (a deleted or renamed one, say);
              the first is the main. Click a name twice to take it off.
            </p>
            <ul class="chips">
              {#each r.characters as c (c)}
                <li>
                  <button class={['chip', { armed: armed === `${r.id}/${c}` }]} onclick={() => dropCharacter(r, c)}>
                    {c} <span aria-hidden="true">{armed === `${r.id}/${c}` ? 'remove?' : '×'}</span>
                  </button>
                </li>
              {/each}
            </ul>
          </li>
        {/each}
      </ul>
      {#if deleting}
        <div class="confirm">
          <label for="confirm">Type <b>{confirmWord(deleting)}</b> to delete {label(deleting)} for good:</label>
          <input id="confirm" type="text" bind:value={typed} autocomplete="off" />
          <div class="row">
            <button class="btn danger" disabled={typed.trim() !== confirmWord(deleting)} onclick={confirmDelete}>Delete for good</button>
            <button class="btn" onclick={() => (deleting = null)}>Cancel</button>
          </div>
        </div>
      {/if}
    {/if}
  </section>
  <p><button class="linkish" onclick={() => go('/')}>Back to the start</button></p>
{/if}

<style>
  h1 { margin-bottom: 16px; }
  section { display: grid; gap: 10px; margin-bottom: 16px; }
  .row { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; }
  .rows { list-style: none; padding: 0; margin: 0; }
  .rows li { display: flex; align-items: center; gap: 12px; padding: 10px 0; border-top: 1px solid var(--line); }
  .rows li:first-child { border-top: 0; }
  .rows span { flex: 1; display: grid; }
  .rows li.stack { display: grid; gap: 8px; }
  .settings { justify-content: flex-start; gap: 20px; }
  .field { display: grid; gap: 4px; }
  .field span { flex: none; }
  select { font: inherit; color: var(--text); background: var(--card); border: 1px solid var(--edge); border-radius: 6px; padding: 8px 10px; min-height: 40px; min-width: 220px; }
  .check { display: flex; align-items: center; gap: 8px; min-height: 40px; }
  .check input { width: 18px; height: 18px; accent-color: var(--gold); }
  .check span { flex: none; display: inline; }
  .chips { list-style: none; padding: 0; margin: 0; display: flex; flex-wrap: wrap; gap: 6px; }
  .chips li { padding: 0; border: 0; }
  .chip { border: 1px solid var(--edge); background: var(--card); border-radius: 999px; padding: 3px 10px; font-size: 13px; color: var(--soft); min-height: 30px; }
  .chip span { color: var(--muted); margin-left: 4px; }
  .chip:hover { border-color: var(--danger); }
  .chip.armed { border-color: var(--danger); color: var(--danger); }
  .chip.armed span { color: var(--danger); }
  .note { background: var(--card); border-left: 3px solid var(--gold); padding: 10px 14px; border-radius: 6px; margin-bottom: 16px; }
  .danger { border-color: #4a2f2c; }
  .toggle { background: none; border: 0; padding: 0; text-align: left; font-weight: 600; color: var(--soft); min-height: 32px; }
  .confirm { display: grid; gap: 8px; padding: 12px; background: var(--card); border-radius: 8px; }
  .linkish { background: none; border: 0; padding: 0; color: var(--gold-text); text-decoration: underline; }
</style>
