<script lang="ts">
  import { leaderboard, myRosters, type LeaderRow, type Me } from '../lib/api';
  import { n, rank, when } from '../lib/format';

  let { user }: { user: Me | null | undefined } = $props();

  let rows = $state<LeaderRow[] | null>(null);
  let total = $state(0);
  let failed = $state<string | null>(null);
  let query = $state('');
  /** The player's own rosters, marked in the list. */
  let mine = $state(new Set<number>());

  leaderboard().then(
    (b) => {
      rows = b.rosters;
      total = b.achievements;
    },
    (e) => (failed = String(e?.message ?? e))
  );
  $effect(() => {
    if (user) myRosters().then((r) => (mine = new Set(r.map((x) => x.id))), () => {});
  });

  /** Place by points: rosters with equal points share a place. */
  const ranked = $derived.by(() => {
    let place = 0;
    let last = -1;
    return (rows ?? []).map((r, i) => {
      if (r.points !== last) {
        place = i + 1;
        last = r.points;
      }
      return { ...r, place, title: rank(r.points) };
    });
  });
  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return q ? ranked.filter((r) => (r.main ?? '').toLowerCase().includes(q)) : ranked;
  });
  const href = (r: LeaderRow) => `/roster/${encodeURIComponent(r.main ?? String(r.id))}`;
</script>

<section class="head">
  <h1>Leaderboard</h1>
  <p class="muted">
    Rosters by achievement points, the way the game counts them: 20, 30 or 50 for each fully completed
    achievement by grade, none for Legacy. Click a roster to see its achievements.
  </p>
</section>

{#if failed}
  <section class="card"><p class="muted">The leaderboard couldn't load: {failed}</p></section>
{:else if !rows}
  <p class="muted">Loading the leaderboard…</p>
{:else if rows.length === 0}
  <section class="card"><p class="muted">No rosters yet. Upload yours with Arkward Companion to be the first.</p></section>
{:else}
  <div class="tools">
    <label class="sr" for="find">Find a roster</label>
    <input id="find" type="search" placeholder="Find a roster by its main…" bind:value={query} autocomplete="off" />
    <span class="muted small">{n(rows.length)} {rows.length === 1 ? 'roster' : 'rosters'}</span>
  </div>
  <div class="table card">
    <table>
      <thead>
        <tr>
          <th scope="col" class="num">#</th>
          <th scope="col">Roster</th>
          <th scope="col" class="hide-s">Rank</th>
          <th scope="col" class="num">Points</th>
          <th scope="col" class="num hide-s">Achievements</th>
          <th scope="col" class="hide-m">Updated</th>
        </tr>
      </thead>
      <tbody>
        {#each shown as r (r.id)}
          <tr class={{ you: mine.has(r.id) }} style:--rc={r.title.color}>
            <td class="num place p{r.place}">{r.place}</td>
            <td>
              <a href={href(r)}><b>{r.main ?? `Roster ${r.id}`}</b></a>
              {#if mine.has(r.id)}<span class="tag">you</span>{/if}
              <small class="muted">{r.characters} {r.characters === 1 ? 'character' : 'characters'}</small>
            </td>
            <td class="hide-s"><span class="title">{r.title.name}</span></td>
            <td class="num"><b>{n(r.points)}</b></td>
            <td class="num hide-s">{n(r.complete)} <span class="muted">/ {n(total)}</span></td>
            <td class="hide-m muted small">{when(r.updated_at)}</td>
          </tr>
        {:else}
          <tr><td colspan="6" class="muted">No roster's main matches “{query}”.</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
  <p class="muted small foot">
    Your own rosters are listed once uploaded. To pick the name shown, or to leave a roster off this list, go to
    <a href="/account">your account</a>.
  </p>
{/if}

<style>
  .head { display: grid; gap: 6px; margin-bottom: 18px; }
  .head p { max-width: 720px; }
  .tools { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; margin-bottom: 12px; }
  .tools input { flex: 1 1 260px; max-width: 360px; }
  .table { padding: 0; overflow-x: auto; }
  table { width: 100%; border-collapse: collapse; }
  th, td { padding: 10px 14px; text-align: left; border-bottom: 1px solid var(--line); vertical-align: middle; }
  th { font-size: 13px; font-weight: 600; color: var(--muted); }
  tbody tr:last-child td { border-bottom: 0; }
  tbody tr:hover { background: var(--card); }
  .num { text-align: right; font-variant-numeric: tabular-nums; }
  td a { color: var(--text); text-decoration: none; }
  td a:hover { color: var(--gold-text); text-decoration: underline; }
  td small { display: block; }
  .place { color: var(--muted); font-weight: 600; width: 3em; }
  .p1 { color: #f0c75e; }
  .p2 { color: #d4d7dd; }
  .p3 { color: #d39a62; }
  .title { color: var(--rc); font-family: Georgia, 'Times New Roman', serif; }
  .you { background: color-mix(in srgb, var(--gold) 7%, transparent); }
  .tag { margin-left: 6px; padding: 1px 7px; border-radius: 999px; font-size: 12px; font-weight: 600;
    background: color-mix(in srgb, var(--gold) 20%, transparent); color: var(--gold-text); }
  .foot { margin-top: 12px; }
  .sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  @media (max-width: 760px) { .hide-m { display: none; } }
  @media (max-width: 520px) { .hide-s { display: none; } th, td { padding: 10px; } }
</style>
