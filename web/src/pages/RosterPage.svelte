<script lang="ts">
  import { untrack } from 'svelte';
  import { catalog, roster, HttpError, type CatalogEntry, type Roster } from '../lib/api';
  import Grade from '../lib/Grade.svelte';
  import GroupMenu from '../lib/GroupMenu.svelte';
  import Count from '../lib/Count.svelte';
  import RankBadge from '../lib/RankBadge.svelte';
  import { gameDate, n, points, rank, target, tidy, when } from '../lib/format';

  /** The roster's number or one of its characters' names. */
  let { id }: { id: string } = $props();

  let data = $state<Roster | null>(null);
  let cat = $state<Map<number, CatalogEntry> | null>(null);
  let failed = $state<string | null>(null);
  /** The groups picked on the tiles (null: all of them; empty: none), and whether the list
   *  shows the most recently completed instead of everything. */
  let picked = $state<string[] | null>(null);
  let recent = $state(false);
  function toggleGroup(name: string) {
    // Every tile toggles its group; from "all groups" a click drops that one and keeps the rest.
    const now = picked ?? categories.map((c) => c.name);
    picked = now.includes(name) ? now.filter((g) => g !== name) : [...now, name];
    recent = false;
    query = '';
  }
  let query = $state('');
  /** Which achievements a category or search shows. */
  let status = $state<'todo' | 'complete' | 'all'>('todo');

  // The page is re-created for another roster (see App.svelte), so reading `id` once is right.
  const rosterId = untrack(() => id);
  Promise.all([roster(rosterId), catalog()]).then(
    ([r, c]) => {
      data = r;
      cat = c;
    },
    (e) => (failed = e instanceof HttpError && e.status === 404 ? 'There is no roster with this name or number.' : String(e))
  );

  type Status = 'complete' | 'progress' | 'none';

  interface Item {
    id: number;
    /** Position in codex's list (the game's order); roster-only ids go last. */
    order: number;
    info: CatalogEntry | undefined;
    steps: { step: number; at: string }[];
    progress: { step: number; values: number[] }[];
    latest: string;
    /** Every step done: completed steps and none in progress. */
    complete: boolean;
    status: Status;
  }

  /**
   * Codex's "Chronicle" group (ids 80000001+, no text): not achievements but the game's own
   * statistics kept as counters (login days, hidden achievements done, …). The game lists no such
   * group, so they stay out of the lists, totals and points.
   */
  const isRecord = (id: number, info: CatalogEntry | undefined) => info?.category === 'Chronicle' || id >= 80000000;

  /**
   * How many steps the game counts for an achievement, from codex's step list. Codex separates
   * steps by reward lines, but a few use them between parallel goals of one step too ("Destroy
   * Veorix's horns / chin / tail 5 times"): different goals with the same target are one step.
   * Real steps raise the target (10 → 100 → 1,000) or have none (Rapport: Amicable → Trusted).
   */
  /** The achievement's steps, each a list of goals. Codex gives parallel goals (same target,
   *  different texts, e.g. horns / chin / tail 5 times) a reward line each, so they look like
   *  steps; in game they are one step whose goals count separately. */
  function stepGoals(info: CatalogEntry | undefined): string[][] | undefined {
    const steps = info?.steps;
    if (!steps?.length) return undefined;
    if (steps.length > 1) {
      const nums = steps.map((g) => (g.join(' ').match(/\d[\d,]*/g) ?? []).join('|'));
      const texts = new Set(steps.map((g) => g.join('|')));
      if (nums[0] && nums.every((x) => x === nums[0]) && texts.size === steps.length) return [steps.flat()];
    }
    return steps;
  }
  const stepCount = (info: CatalogEntry | undefined) => stepGoals(info)?.length;

  const items = $derived.by(() => {
    if (!data || !cat) return [] as Item[];
    // Every achievement in the catalog, started or not: the game only sends started ones.
    const byId = new Map<number, Item>();
    const add = (a: number, info: CatalogEntry | undefined) => {
      const it: Item = { id: a, order: byId.size, info, steps: [], progress: [], latest: '', complete: false, status: 'none' };
      byId.set(a, it);
      return it;
    };
    for (const [a, info] of cat) if (!isRecord(a, info)) add(a, info);
    const get = (a: number) => byId.get(a) ?? add(a, undefined);
    for (const [a, step, at] of data.steps) {
      if (isRecord(a, cat.get(a))) continue;
      const it = get(a);
      it.steps.push({ step, at });
      if (at > it.latest) it.latest = at;
    }
    for (const [a, step, values] of data.progress) if (!isRecord(a, cat.get(a))) get(a).progress.push({ step, values });
    for (const it of byId.values()) {
      // All steps done. Without codex's step list: some done and none in progress (a step not
      // started yet sends no counter, so this can call a half-done achievement complete).
      const total = stepCount(it.info);
      it.complete = it.progress.length === 0 && (total ? it.steps.length >= total : it.steps.length > 0);
      it.status = it.complete ? 'complete' : it.steps.length || it.progress.length ? 'progress' : 'none';
    }
    return [...byId.values()];
  });

  const categoryOf = (it: Item) => it.info?.category ?? 'Other';
  /** Codex lists it, the game doesn't (removed content, never released). */
  const retired = (it: Item) => !!it.info?.not_in_game;
  /** In the game, but nobody can earn it right now (a done one is just done). */
  const blocked = (it: Item) => !it.complete && !!it.info?.unobtainable;

  // The reader's choice, kept in this browser. Defaults follow the game: it shows (and counts)
  // the unobtainable ones, and has no idea of the ones not in it.
  const SHOW_KEY = 'arkward.show';
  const saved = (() => {
    try {
      return JSON.parse(localStorage.getItem(SHOW_KEY) ?? '{}') as { blocked?: boolean; retired?: boolean };
    } catch {
      return {};
    }
  })();
  let showBlocked = $state(saved.blocked ?? true);
  let showRetired = $state(saved.retired ?? false);
  $effect(() => {
    try {
      localStorage.setItem(SHOW_KEY, JSON.stringify({ blocked: showBlocked, retired: showRetired }));
    } catch {
      /* private mode: the choice lasts until the page closes */
    }
  });
  /** Shown and counted like any other, or left out of the lists and every count. */
  const visible = (it: Item) => (showRetired || !retired(it)) && (showBlocked || !blocked(it));
  /** [category, complete, total], in codex's order of categories. */
  const categories = $derived.by(() => {
    // [complete, all, points still to earn]
    const counts = new Map<string, [number, number, number]>();
    for (const it of items) {
      if (!visible(it)) continue;
      const c = counts.get(categoryOf(it)) ?? [0, 0, 0];
      c[1]++;
      if (it.complete) c[0]++;
      else c[2] += points(it.info?.grade, it.info?.category);
      counts.set(categoryOf(it), c);
    }
    return [...counts].map(([name, [done, all, xpLeft]]) => ({ name, done, all, xpLeft }));
  });
  const inPicked = (it: Item) => !picked || picked.includes(categoryOf(it));
  const allPicked = $derived(!picked || categories.every((c) => picked!.includes(c.name)));
  /** "All groups": on when every group is picked, then a click turns them all off. */
  function toggleAll() {
    picked = allPicked ? [] : null;
    query = '';
  }

  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q && recent)
      return items.filter((it) => it.latest && visible(it) && inPicked(it)).sort((a, b) => b.latest.localeCompare(a.latest)).slice(0, 60);
    let list = (q
      ? items.filter((it) => (it.info?.name ?? String(it.id)).toLowerCase().includes(q) || it.info?.description?.toLowerCase().includes(q))
      : items.filter(inPicked)
    ).filter(visible);
    if (status === 'todo') list = list.filter((it) => !it.complete);
    else if (status === 'complete') list = list.filter((it) => it.complete);
    // Codex's (the game's) order; ones nobody can earn right now after the rest, then ones not
    // in the game at all.
    const last = (it: Item) => (retired(it) ? 2 : blocked(it) ? 1 : 0);
    return list.sort((a, b) => last(a) - last(b) || a.order - b.order);
  });
  const filtering = $derived(!!query.trim() || !recent);

  /** Legacy achievements give no points and aren't in the game's totals. */
  const counted = (it: Item) => categoryOf(it) !== 'Legacy' && visible(it);

  /** Points from fully completed achievements, and what the rest would add. */
  const score = $derived.by(() => {
    let got = 0;
    let left = 0;
    for (const it of items) {
      if (!counted(it)) continue;
      const p = points(it.info?.grade, it.info?.category);
      if (it.complete) got += p;
      else left += p;
    }
    return { got, left, ...rank(got) };
  });

  const totals = $derived({
    complete: items.filter((it) => it.complete && counted(it)).length,
    all: items.filter(counted).length
  });
  const STATUSES: [typeof status, string][] = [
    ['todo', 'To do'],
    ['complete', 'Complete'],
    ['all', 'All']
  ];

  /** A lone counter with nothing to name it (the goal is the description or the step's own
   *  text): shown on that line, at the right, instead of on a line of its own. */
  function lone(it: Item, step: number, values: number[], named: boolean) {
    const cs = counters(it, step, values);
    const c = cs.length === 1 ? cs[0] : undefined;
    return c && c.check === undefined && (!named || !c.label) ? c : undefined;
  }

  /** The one counter of a single-step achievement, when it needs no label of its own. */
  const soleCounter = (it: Item) =>
    !ladder(it) && it.progress.length === 1 && it.progress[0]
      ? lone(it, it.progress[0].step, it.progress[0].values, true)
      : undefined;

  /**
   * Every step of a multi-step achievement, from codex: done (with the date), the one being
   * worked on (with its counters, when the game sent any), and the ones after it. Undefined for
   * single-step achievements, whose counters show on their own.
   */
  function ladder(it: Item) {
    const goals = stepGoals(it.info);
    if (!goals || goals.length < 2) return undefined;
    const at = new Map(it.steps.map((s) => [s.step, s.at]));
    const values = new Map(it.progress.map((p) => [p.step, p.values]));
    const next = goals.findIndex((_, i) => !at.has(i + 1)) + 1;
    return goals.map((g, i) => {
      const step = i + 1;
      return {
        step,
        goals: g,
        at: at.get(step),
        values: values.get(step),
        state: at.has(step) ? 'done' : step === next || values.has(step) ? 'now' : 'later'
      };
    });
  }

  /**
   * Labels for a step's counters. Codex lists one objective line per counter (several counters in
   * one step, like "Use Black Mist 100 times") or one line per step ("Delete a character",
   * "Delete 10 characters"); "(520 XP)" lines between steps are rewards.
   */
  function counters(it: Item, step: number, values: number[]) {
    const obj = (it.info?.objectives ?? []).filter((l) => !/^\(\d+ XP\)$/.test(l));
    // This step's goals from codex: one per counter, or a single goal for a single counter.
    const goals = stepGoals(it.info)?.[step - 1];
    const rows = values.map((v, i) => {
      const line = goals
        ? goals.length === values.length
          ? goals[i]
          : undefined
        : obj.length === values.length && values.length > 1
          ? obj[i]
          : values.length === 1
            ? obj[step - 1]
            : undefined;
      // No objective line (e.g. "Reach 1,500 accumulated login days"): the description says it.
      const goal = line ?? (values.length === 1 && !obj.length ? it.info?.description || undefined : undefined);
      const t = goal ? target(goal) : null;
      return { label: line ? tidy(line) : values.length > 1 ? `Counter ${i + 1}` : '', value: v, target: t };
    });
    // A checklist: a step of several goals where the game sends a 1/0 flag per goal, not a
    // count ("Own 10 / 25 / … 150 outfits", "Mount the brown / white / black horse", "Cut off
    // the tail within 7 minutes"). Goals sharing one target above 1 (Veorix's horns / chin /
    // tail 5 times) are real counts, even while they read 0 or 1.
    const targets = new Set(rows.map((r) => r.target));
    const sharedCount = targets.size === 1 && (rows[0]?.target ?? 1) > 1;
    if (rows.length > 1 && !sharedCount && rows.every((r) => r.value === 0 || r.value === 1))
      return rows.map((r) => ({ ...r, target: null, check: r.value === 1 }));
    return rows.map((r) => ({ ...r, check: undefined as boolean | undefined }));
  }
</script>

{#snippet trophy(done: boolean)}
  <svg class={['trophy', { done }]} viewBox="0 0 16 16" width="14" height="14" aria-label={done ? 'done' : 'not done'} role="img">
    <path d="M4 2h8v3a4 4 0 0 1-8 0z M4 3H1.5a2.5 2.5 0 0 0 2.7 3.4 M12 3h2.5a2.5 2.5 0 0 1-2.7 3.4 M7 9h2v2.5H7z M4.5 12h7v2h-7z" />
  </svg>
{/snippet}

{#snippet inlineCounter(c: ReturnType<typeof counters>[number])}
  <span class="inline-counter small">
    <b>{n(c.value)}{#if c.target}<span class="muted"> / {n(c.target)}</span>{/if}</b>
    {#if c.target}<meter min="0" max={c.target} value={Math.min(c.value, c.target)}></meter>{/if}
  </span>
{/snippet}

{#snippet counterRow(c: ReturnType<typeof counters>[number])}
  <li class={['small', { goal: c.check !== undefined, checked: c.check }]}>
    <span>{#if c.check !== undefined}{@render trophy(c.check)} {/if}{c.label}</span>
    {#if c.check === undefined}
      <b>{n(c.value)}{#if c.target}<span class="muted"> / {n(c.target)}</span>{/if}</b>
      {#if c.target}<meter min="0" max={c.target} value={Math.min(c.value, c.target)}></meter>{/if}
    {/if}
  </li>
{/snippet}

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

  <section class="card score" style:--rc={score.color}>
    <RankBadge name={score.name} color={score.color} />
    <div>
      <span class="muted small">Achievement points</span>
      <b><Count value={score.got} /></b>
    </div>
    <div class="rank">
      <span class="small">Rank {score.rank}: <b><Count value={score.into} /></b> <span class="muted">/ {n(score.size)}</span></span>
      <meter min="0" max={score.size} value={score.into}></meter>
      <span class="small">
        <b><Count value={totals.complete} /></b> <span class="muted">/ {n(totals.all)} achievements complete ·</span>
        <b><Count value={totals.all ? Math.floor((100 * totals.complete) / totals.all) : 0} suffix="%" /></b>
        <span class="muted">·</span> <b class="xpleft"><Count value={score.left} /> XP left</b>
        <span class="muted">· Legacy gives none</span>
      </span>
    </div>
  </section>

  <section class="browse">
    <GroupMenu
      groups={categories}
      selected={query ? [] : (picked ?? categories.map((c) => c.name))}
      ontoggle={toggleGroup}
    />
    <div class="tools">
      <div class="tabs">
        <button aria-pressed={allPicked && !query} class={{ on: allPicked && !query }} onclick={toggleAll}>
          All groups
        </button>
        <button aria-pressed={recent && !query} class={{ on: recent && !query }} onclick={() => { recent = !recent; query = ''; }}>
          Recently completed
        </button>
      </div>
      <input type="search" placeholder="Search achievements" aria-label="Search achievements" bind:value={query} />
    </div>
    {#if filtering}
      <div class="status" role="group" aria-label="Show">
        {#each STATUSES as [key, label] (key)}
          <button aria-pressed={status === key} class={{ on: status === key }} onclick={() => (status = key)}>{label}</button>
        {/each}
        <label class="toggle small"><input type="checkbox" bind:checked={showBlocked} /> Show not obtainable now</label>
        <label class="toggle small"><input type="checkbox" bind:checked={showRetired} /> Show not in game</label>
      </div>
    {/if}

    {#if shown.length === 0}
      <p class="muted">{picked?.length === 0 && !query ? 'No group picked: pick one or more above.' : 'Nothing here.'}</p>
    {/if}
    <ul class="list">
      {#each shown as it (it.id)}
        <li class={['card', 'item', { complete: it.complete, untouched: it.status === 'none', retired: retired(it), blocked: blocked(it) }]}>
          {#if it.info?.icon}
            <img src="/icons/achievements/{it.info.icon}" width="48" height="48" alt="" loading="lazy" />
          {:else}
            <div class="noicon" aria-hidden="true"></div>
          {/if}
          <div class="body">
            <div class="title">
              <b class="name grade{it.info?.grade ?? ''}"><Grade grade={it.info?.grade} />{it.info?.name || `Achievement #${it.id}`}</b>
              {#if it.complete}<span class="complete-tag">Complete</span>{/if}
              {#if it.info?.not_in_game}<span class="retired-tag">Not in game</span>
              {:else if blocked(it)}<span class="blocked-tag">Not obtainable now</span>{/if}
              {#if it.info?.subcategory}<span class="muted small">{it.info.subcategory}</span>{/if}
              <a class="codex small" href="https://lostarkcodex.com/us/achievement/{it.id}/" target="_blank" rel="noopener"
                aria-label="{it.info?.name || `Achievement #${it.id}`} on lostarkcodex">codex ↗</a>
            </div>
            {#if it.info?.description || soleCounter(it)}
              <div class="descline">
                <p class="soft small">{tidy(it.info?.description ?? '')}</p>
                {#if soleCounter(it)}{@render inlineCounter(soleCounter(it)!)}{/if}
              </div>
            {/if}
            {#if it.info?.not_in_game}<p class="small when">Not in the game: {it.info.not_in_game}. Not counted in any total.</p>
            {:else if blocked(it)}<p class="small when">Not obtainable right now: {it.info?.unobtainable}.</p>
            {:else if it.status === 'none'}<p class="small when">Not started</p>{/if}
            {#if it.steps.length}
              <p class="small when">
                {#if it.complete}
                  {it.steps.length === 1 ? 'Completed' : `All ${it.steps.length} steps completed`} on {gameDate(it.latest)}
                {:else}
                  {it.steps.length}{#if stepCount(it.info)} / {stepCount(it.info)}{/if} {it.steps.length === 1 && !stepCount(it.info) ? 'step' : 'steps'} completed · last on {gameDate(it.latest)}
                {/if}
              </p>
            {/if}
            {#if ladder(it)}
              <ol class="ladder">
                {#each ladder(it) as st (st.step)}
                  <li class={st.state}>
                    <span class="mark">{@render trophy(st.state === 'done')}</span>
                    <span class="text small">{st.goals.map(tidy).join(' · ')}</span>
                    {#if st.values && lone(it, st.step, st.values, false)}
                      {@render inlineCounter(lone(it, st.step, st.values, false)!)}
                    {:else}
                      <span class="muted small">{st.at ? gameDate(st.at) : ''}</span>
                    {/if}
                    {#if st.values && !lone(it, st.step, st.values, false)}
                      <ul class="counters">
                        {#each counters(it, st.step, st.values) as c, i (i)}
                          {@render counterRow({ ...c, label: st.goals.length > 1 ? c.label : '' })}
                        {/each}
                      </ul>
                    {/if}
                  </li>
                {/each}
              </ol>
            {/if}
            {#each ladder(it) || soleCounter(it) ? [] : it.progress as p (p.step)}
              <ul class="counters">
                {#each counters(it, p.step, p.values) as c, i (i)}
                  {@render counterRow(c)}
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
  .score { display: flex; flex-wrap: wrap; align-items: center; gap: 12px 32px; margin-bottom: 12px; border-color: #5a4a22; }
  .score > div:nth-child(2) { display: grid; }
  .score > div:nth-child(2) b { font-size: 32px; color: var(--gold-text); line-height: 1.1; }
  .rank { display: grid; gap: 4px; flex: 1; min-width: 240px; }
  .rank .xpleft { color: #6ee0a8; font-weight: 600; }
  .rank meter { width: 100%; height: 10px; accent-color: var(--rc); }
  .rank meter::-webkit-meter-optimum-value { background: var(--rc); }
  .rank meter::-moz-meter-bar { background: var(--rc); }
  .tools { display: flex; flex-wrap: wrap; gap: 12px; align-items: center; justify-content: space-between; margin-bottom: 14px; }
  .tabs { display: flex; flex-wrap: wrap; gap: 6px; }
  .tabs button { border: 1px solid var(--edge); background: transparent; border-radius: 999px; padding: 5px 12px; font-size: 13px; color: var(--soft); min-height: 34px; }
  .tabs button.on { background: var(--gold); border-color: var(--gold); color: #1b1b1d; font-weight: 600; }
  .tools input { width: 240px; }
  .list { list-style: none; padding: 0; margin: 0; display: grid; gap: 8px; }
  .item { display: flex; gap: 14px; padding: 12px 14px; }
  /* Completed: the gold bookmark down the left edge, as in game (and on loatools). */
  .item.complete { border-left: 4px solid #ffd700; padding-left: 10px; background: color-mix(in srgb, #ffd700 7%, var(--panel)); }
  .item.untouched > img, .item.untouched .body { opacity: 0.55; }
  .status { display: flex; flex-wrap: wrap; gap: 6px; margin: -4px 0 14px; }
  .status button { border: 1px solid var(--edge); background: transparent; border-radius: 6px; padding: 4px 12px; font-size: 13px; color: var(--soft); min-height: 32px; }
  .status button.on { border-color: var(--gold); color: var(--gold-text); }
  .item.retired > img, .item.retired .body { opacity: 0.45; }
  .item.retired { border-style: dashed; }
  .toggle { display: inline-flex; align-items: center; gap: 6px; color: var(--soft); margin-left: 8px; cursor: pointer; }
  .toggle input {
    appearance: none; position: relative; width: 34px; height: 18px; margin: 0; border-radius: 999px;
    background: var(--edge); border: 1px solid #4a4d55; cursor: pointer; flex: none;
  }
  .toggle input::after {
    content: ''; position: absolute; top: 2px; left: 2px; width: 12px; height: 12px; border-radius: 50%; background: var(--soft);
  }
  .toggle input:checked { background: color-mix(in srgb, var(--gold) 55%, #2a2b2f); border-color: var(--gold); }
  .toggle input:checked::after { transform: translateX(16px); background: #fff3d1; }
  @media (prefers-reduced-motion: no-preference) {
    .toggle input, .toggle input::after { transition: transform 0.2s, background 0.2s, border-color 0.2s; }
  }
  .ladder { list-style: none; padding: 0; margin: 6px 0 0; display: grid; gap: 3px; }
  .ladder > li { display: grid; grid-template-columns: 16px 1fr auto; column-gap: 8px; align-items: center; }
  .ladder > li > .counters { grid-column: 2 / -1; margin: 2px 0 4px; }
  .ladder .mark { display: flex; justify-content: center; }
  .ladder .done .text { color: var(--soft); }
  .ladder .now .text { color: var(--text); font-weight: 600; }
  .ladder .later { opacity: 0.55; }
  .trophy { fill: #6b6e75; vertical-align: -2px; flex: none; }
  .trophy.done { fill: #ffd24a; }
  .counters li.goal { grid-template-columns: 1fr; }
  .counters li.goal:not(.checked) > span { color: var(--muted); }
  .blocked-tag { font-size: 11px; font-weight: 700; color: var(--warn); text-transform: uppercase; letter-spacing: 0.04em; }
  .retired-tag { font-size: 11px; font-weight: 700; color: var(--muted); text-transform: uppercase; letter-spacing: 0.04em; }
  .complete-tag { font-size: 11px; font-weight: 700; color: #ffd24a; text-transform: uppercase; letter-spacing: 0.04em; }
  .item img, .noicon { width: 48px; height: 48px; border-radius: 6px; flex: none; background: var(--card); }
  .body { display: grid; gap: 4px; flex: 1; }
  .name { display: inline-flex; align-items: center; gap: 6px; }
  /* Name colours as in game: uncommon green, rare blue; normal stays white. */
  .grade1 { color: #8fd14f; }
  .grade2 { color: #4cb4f5; }
  .codex { margin-left: auto; color: var(--muted); text-decoration: none; white-space: nowrap; }
  .codex:hover, .codex:focus-visible { color: var(--gold-text); text-decoration: underline; }
  .title { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 10px; }
  .soft { color: var(--soft); }
  .when { color: var(--muted); }
  .complete .when { color: #e6c35c; }
  .descline { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 12px; }
  .descline > .inline-counter { margin-left: auto; }
  .descline > p { flex: 1; }
  .inline-counter { display: inline-flex; align-items: center; gap: 10px; white-space: nowrap; justify-self: end; }
  .inline-counter meter { width: 120px; }
  .counters { list-style: none; padding: 0; margin: 2px 0 0; display: grid; gap: 4px; }
  .counters li { display: grid; grid-template-columns: 1fr auto 120px; gap: 10px; align-items: center; }
  meter { width: 120px; height: 8px; }
  @media (max-width: 600px) {
    .tools input { width: 100%; }
    .counters li { grid-template-columns: 1fr auto; }
    meter { display: none; }
  }
</style>
