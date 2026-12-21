<script lang="ts">
  import { untrack } from 'svelte';
  import { catalog, roster, HttpError, type CatalogEntry, type Roster } from '../lib/api';
  import Grade from '../lib/Grade.svelte';
  import { gameDate, n, target, tidy, when } from '../lib/format';

  let { id }: { id: number } = $props();

  let data = $state<Roster | null>(null);
  let cat = $state<Map<number, CatalogEntry> | null>(null);
  let failed = $state<string | null>(null);
  let tab = $state('Recent');
  let query = $state('');

  // The page is re-created for another roster (see App.svelte), so reading `id` once is right.
  const rosterId = untrack(() => id);
  Promise.all([roster(rosterId), catalog()]).then(
    ([r, c]) => {
      data = r;
      cat = c;
    },
    (e) => (failed = e instanceof HttpError && e.status === 404 ? 'There is no roster with this number.' : String(e))
  );

  interface Item {
    id: number;
    info: CatalogEntry | undefined;
    steps: { step: number; at: string }[];
    progress: { step: number; values: number[] }[];
    latest: string;
  }

  const items = $derived.by(() => {
    if (!data || !cat) return [] as Item[];
    const byId = new Map<number, Item>();
    const get = (a: number) => {
      let it = byId.get(a);
      if (!it) byId.set(a, (it = { id: a, info: cat!.get(a), steps: [], progress: [], latest: '' }));
      return it;
    };
    for (const [a, step, at] of data.steps) {
      const it = get(a);
      it.steps.push({ step, at });
      if (at > it.latest) it.latest = at;
    }
    for (const [a, step, values] of data.progress) get(a).progress.push({ step, values });
    return [...byId.values()];
  });

  const categoryOf = (it: Item) => it.info?.category ?? 'Other';
  const categories = $derived.by(() => {
    const counts = new Map<string, number>();
    for (const it of items) counts.set(categoryOf(it), (counts.get(categoryOf(it)) ?? 0) + 1);
    return [...counts].sort((a, b) => b[1] - a[1]);
  });

  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    let list = q
      ? items.filter((it) => (it.info?.name ?? String(it.id)).toLowerCase().includes(q) || it.info?.description?.toLowerCase().includes(q))
      : tab === 'Recent'
        ? items.filter((it) => it.latest)
        : tab === 'In progress'
          ? items.filter((it) => it.progress.length)
          : items.filter((it) => categoryOf(it) === tab);
    if (tab === 'Recent' && !q) return [...list].sort((a, b) => b.latest.localeCompare(a.latest)).slice(0, 60);
    return [...list].sort((a, b) => (a.info?.name ?? '').localeCompare(b.info?.name ?? ''));
  });

  const totals = $derived({
    steps: data?.steps.length ?? 0,
    achievements: items.filter((it) => it.steps.length).length,
    progress: data?.progress.length ?? 0
  });

  /**
   * Labels for a step's counters. Codex lists one objective line per counter (several counters in
   * one step, like "Use Black Mist 100 times") or one line per step ("Delete a character",
   * "Delete 10 characters"); "(520 XP)" lines between steps are rewards.
   */
  function counters(it: Item, step: number, values: number[]) {
    const obj = (it.info?.objectives ?? []).filter((l) => !/^\(\d+ XP\)$/.test(l));
    return values.map((v, i) => {
      const line =
        obj.length === values.length && values.length > 1 ? obj[i] : values.length === 1 ? obj[step - 1] : undefined;
      // No objective line (e.g. "Reach 1,500 accumulated login days"): the description says it.
      const goal = line ?? (values.length === 1 && !obj.length ? it.info?.description || undefined : undefined);
      const t = goal ? target(goal) : null;
      return { label: line ? tidy(line) : values.length > 1 ? `Counter ${i + 1}` : 'Progress', value: v, target: t };
    });
  }
</script>

{#if failed}
  <section class="card"><h1>Roster not found</h1><p class="muted">{failed}</p></section>
{:else if !data || !cat}
  <p class="muted">Loading roster…</p>
{:else}
  <section class="head">
    <h1>{data.characters[0] ?? `Roster ${data.id}`}{data.characters.length > 1 ? `'s roster` : ''}</h1>
    <p class="muted small">Updated {when(data.updated_at)} by Arkward Companion</p>
    {#if data.characters.length}
      <ul class="chars">{#each data.characters as c (c)}<li>{c}</li>{/each}</ul>
    {/if}
  </section>

  <section class="totals">
    <div class="card"><b>{n(totals.steps)}</b><span>Completed steps</span></div>
    <div class="card"><b>{n(totals.achievements)}</b><span>Achievements with progress</span></div>
    <div class="card"><b>{n(totals.progress)}</b><span>Steps in progress</span></div>
  </section>

  <section class="browse">
    <div class="tools">
      <div class="tabs" role="tablist">
        {#each [['Recent', 0], ['In progress', totals.progress], ...categories] as [name, count] (name)}
          <button role="tab" aria-selected={tab === name && !query} class={{ on: tab === name && !query }} onclick={() => { tab = String(name); query = ''; }}>
            {name}{#if count}<span>{n(Number(count))}</span>{/if}
          </button>
        {/each}
      </div>
      <input type="search" placeholder="Search achievements" aria-label="Search achievements" bind:value={query} />
    </div>

    {#if shown.length === 0}
      <p class="muted">Nothing here.</p>
    {/if}
    <ul class="list">
      {#each shown as it (it.id)}
        <li class="card item">
          {#if it.info?.icon}
            <img src="/icons/achievements/{it.info.icon}" width="48" height="48" alt="" loading="lazy" />
          {:else}
            <div class="noicon" aria-hidden="true"></div>
          {/if}
          <div class="body">
            <div class="title">
              <b class="name grade{it.info?.grade ?? ''}"><Grade grade={it.info?.grade} />{it.info?.name || `Achievement #${it.id}`}</b>
              {#if it.info?.subcategory}<span class="muted small">{it.info.subcategory}</span>{/if}
            </div>
            {#if it.info?.description}<p class="soft small">{tidy(it.info.description)}</p>{/if}
            {#if it.steps.length}
              <p class="small done">
                {it.steps.length === 1 ? 'Completed' : `${it.steps.length} steps completed`} · last {gameDate(it.latest)}
              </p>
            {/if}
            {#each it.progress as p (p.step)}
              <ul class="counters">
                {#each counters(it, p.step, p.values) as c, i (i)}
                  <li class="small">
                    <span>{c.label}</span>
                    <b>{n(c.value)}{#if c.target}<span class="muted"> / {n(c.target)}</span>{/if}</b>
                    {#if c.target}<meter min="0" max={c.target} value={Math.min(c.value, c.target)}></meter>{/if}
                  </li>
                {/each}
              </ul>
            {/each}
          </div>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .head { display: grid; gap: 6px; margin-bottom: 20px; }
  .head h1 { font-size: 28px; }
  .chars { list-style: none; padding: 0; margin: 6px 0 0; display: flex; flex-wrap: wrap; gap: 6px; }
  .chars li { background: var(--card); border: 1px solid var(--line); border-radius: 999px; padding: 2px 12px; font-size: 13px; color: var(--soft); }
  .totals { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; margin-bottom: 24px; }
  .totals .card { display: grid; gap: 2px; }
  .totals b { font-size: 26px; }
  .totals span { color: var(--muted); font-size: 13px; }
  .tools { display: flex; flex-wrap: wrap; gap: 12px; align-items: center; justify-content: space-between; margin-bottom: 14px; }
  .tabs { display: flex; flex-wrap: wrap; gap: 6px; }
  .tabs button { border: 1px solid var(--edge); background: transparent; border-radius: 999px; padding: 5px 12px; font-size: 13px; color: var(--soft); min-height: 34px; }
  .tabs button span { margin-left: 6px; color: var(--muted); }
  .tabs button.on { background: var(--gold); border-color: var(--gold); color: #1b1b1d; font-weight: 600; }
  .tabs button.on span { color: #3b3320; }
  .tools input { width: 240px; }
  .list { list-style: none; padding: 0; margin: 0; display: grid; gap: 8px; }
  .item { display: flex; gap: 14px; padding: 12px 14px; }
  .item img, .noicon { width: 48px; height: 48px; border-radius: 6px; flex: none; background: var(--card); }
  .body { display: grid; gap: 4px; flex: 1; }
  .name { display: inline-flex; align-items: center; gap: 6px; }
  /* Name colours as in game: uncommon green, rare blue; normal stays white. */
  .grade1 { color: #8fd14f; }
  .grade2 { color: #4cb4f5; }
  .title { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 10px; }
  .soft { color: var(--soft); }
  .done { color: var(--ok); }
  .counters { list-style: none; padding: 0; margin: 2px 0 0; display: grid; gap: 4px; }
  .counters li { display: grid; grid-template-columns: 1fr auto 120px; gap: 10px; align-items: center; }
  meter { width: 120px; height: 8px; }
  @media (max-width: 600px) {
    .tools input { width: 100%; }
    .counters li { grid-template-columns: 1fr auto; }
    meter { display: none; }
  }
</style>
