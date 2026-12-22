<script lang="ts">
  /**
   * The achievement groups as a grid of tiles, laid out like the game's achievement screen:
   * one tile per group with a round emblem whose ring fills with the share done. A finished
   * group glows gold. Tiles toggle: pick several groups to list them together. Our own icons.
   */
  import Count from './Count.svelte';

  type Group = { name: string; done: number; all: number; xpLeft: number };
  let {
    groups,
    selected,
    ontoggle
  }: { groups: Group[]; selected: string[]; ontoggle: (name: string) => void } =
    $props();

  /** The game's order; groups it doesn't know (if codex adds one) go after these. */
  const ORDER = ['Achievements', 'Adventure', 'Character', 'Trade Skill', 'Wartorn', 'Raid', 'Sailing', 'Stronghold', 'Hidden', 'Legacy'];
  const COLOR: Record<string, string> = {
    Achievements: '#4a6fb5',
    Adventure: '#24a07f',
    Character: '#a05cc0',
    'Trade Skill': '#b9a22e',
    Wartorn: '#c4443a',
    Raid: '#d0763a',
    Sailing: '#2fa3c9',
    Stronghold: '#6fae35',
    Hidden: '#8b8f98',
    Legacy: '#b08a5a'
  };
  const sorted = $derived(
    [...groups]
      .sort((a, b) => (ORDER.indexOf(a.name) + 1 || 99) - (ORDER.indexOf(b.name) + 1 || 99))
      .map((g) => ({
        ...g,
        color: COLOR[g.name] ?? '#8b8f98',
        full: g.all > 0 && g.done === g.all,
        // Legacy: removed content, mostly no longer obtainable, so no share or ring, just a count.
        legacy: g.name === 'Legacy'
      }))
  );
  // The game rounds down: 99.8% is still 99% until the last one is done.
  const pct = (g: { done: number; all: number }) => (g.all ? Math.floor((100 * g.done) / g.all) : 0);
  const R = 34;
  const C = 2 * Math.PI * R;
</script>

<div class="menu" role="group" aria-label="Achievement groups">
  {#each sorted as g (g.name)}
    <button
      aria-pressed={selected.includes(g.name)}
      aria-label="{g.name}: {g.done} of {g.all} complete"
      class={['tile', { on: selected.includes(g.name), full: g.full }]}
      style:--c={g.color}
      onclick={() => ontoggle(g.name)}
    >
      <span class="name">{g.name}</span>
      <svg class="emblem" viewBox="0 0 80 80" aria-hidden="true">
        <circle cx="40" cy="40" r="38" class="rim" />
        <circle cx="40" cy="40" r="30" class="face" />
        {#if g.legacy}<circle cx="40" cy="40" r={R} class="ornament" />{:else}<circle cx="40" cy="40" r={R} class="track" />{/if}
        <circle cx="40" cy="40" r={R} class="ring" visibility={g.legacy ? 'hidden' : undefined} stroke-dasharray="{(C * g.done) / (g.all || 1)} {C}" transform="rotate(-90 40 40)" />
        <g class="icon" transform="translate(40 40)">
          {#if g.name === 'Achievements'}
            <path d="M-12 -14h24v6a12 12 0 0 1-24 0z M-12 -11h-5a5 5 0 0 0 5 8 M12 -11h5a5 5 0 0 1-5 8 M-3 4h6v6h-6z M-9 10h18v4h-18z" />
            <path class="cut" d="M0 -12l2 4.5 4.8.4-3.7 3.1 1.2 4.7L0 -1.9l-4.3 2.6 1.2-4.7-3.7-3.1 4.8-.4z" />
          {:else if g.name === 'Adventure'}
            <path d="M-17 -10c6-2 12-1 16 3v18c-4-4-10-5-16-3z M17 -10c-6-2-12-1-16 3v18c4-4 10-5 16-3z" />
          {:else if g.name === 'Character'}
            <circle cx="0" cy="-7" r="7" /><path d="M-15 15a15 13 0 0 1 30 0z" />
          {:else if g.name === 'Trade Skill'}
            <path d="M12 -15C-6 -14-13 -2-11 11l-4 5 2 1 4-5C4 13 14 3 12 -15z" />
            <path class="cut" d="M-9 10L7 -8" />
          {:else if g.name === 'Wartorn'}
            <path d="M-14 -14l3-1 19 19-3 3z M14 -14l-3-1-19 19 3 3z M-12 6l6 6-3 3-6-6z M12 6l-6 6 3 3 6-6z" />
          {:else if g.name === 'Raid'}
            <path d="M-12 -16h2v32h-2z M-10 -15c6 -3 10 3 18 0v12c-8 3-12-3-18 0z" />
            <circle cx="5" cy="9" r="4" /><path d="M-2 17a7 6 0 0 1 14 0z" />
          {:else if g.name === 'Sailing'}
            <path d="M-17 7h34l-6 8h-22z M-1 -17v22 M1 -15l11 17h-11z M-3 -11l-10 16h10z" />
          {:else if g.name === 'Stronghold'}
            <path d="M0 -14l13 11h-4v12h-18v-12h-4z" /><path class="cut" d="M-3 9v-7h6v7z" />
            <path d="M-16 0c0 9 5 15 12 17l-1 2c-8-2-14-9-14-19z M16 0c0 9-5 15-12 17l1 2c8-2 14-9 14-19z" />
          {:else if g.name === 'Hidden'}
            <text x="0" y="10" text-anchor="middle" font-size="30" font-weight="700">?</text>
          {:else if g.name === 'Legacy'}
            <path d="M-10 -16h20v3l-8 13 8 13v3h-20v-3l8-13-8-13z" /><path class="cut" d="M-5 12h10l-5-7z" />
          {:else}
            <path d="M0 -14l4 9 10 1-7.5 6.5 2.3 9.5L0 7l-8.8 5 2.3-9.5L-14 -4l10-1z" />
          {/if}
        </g>
      </svg>
      {#if g.legacy}
        <span class="pct" aria-hidden="true">&nbsp;</span>
        <span class="stats"><span><Count value={g.done} /> / <Count value={g.all} /></span></span>
      {:else}
      <span class="pct"><Count value={pct(g)} suffix="%" /></span>
      <span class="stats">
        <span><Count value={g.done} /> / <Count value={g.all} /></span>
        {#if !g.full}
          {#if g.xpLeft}<span class="xp"><Count value={g.xpLeft} /> XP left</span>
          {:else}<span><Count value={g.all - g.done} /> left</span>{/if}
        {/if}
      </span>
      {/if}
    </button>
  {/each}
</div>

<style>
  .menu { display: grid; grid-template-columns: repeat(auto-fill, minmax(138px, 1fr)); gap: 8px; margin-bottom: 16px; }
  @media (min-width: 760px) { .menu { grid-template-columns: repeat(5, 1fr); } }
  .tile {
    position: relative; display: grid; justify-items: center; align-content: start; gap: 4px;
    padding: 10px 8px 8px; min-height: 180px; border-radius: 6px; color: var(--soft);
    border: 1px solid #3d3a35;
    background:
      radial-gradient(ellipse at 50% 45%, rgba(255, 255, 255, 0.05), transparent 65%),
      linear-gradient(160deg, #2a2826, #1c1b1a 60%, #161515);
    box-shadow: inset 0 0 0 3px #1a1918, inset 0 0 0 4px #3a3631;
  }
  .tile:hover { border-color: #6a6253; }
  .tile.on { border-color: var(--gold); box-shadow: inset 0 0 0 3px #1a1918, inset 0 0 0 4px var(--gold), 0 0 12px rgba(217, 180, 90, 0.25); }
  .name { font-family: Georgia, 'Times New Roman', serif; font-size: 16px; color: #e9e1cf; letter-spacing: 0.01em; }
  .emblem { width: 92px; height: 92px; }
  .rim { fill: #121212; stroke: #4b4740; stroke-width: 1.5; }
  .face { fill: color-mix(in srgb, var(--c) 45%, #121212); stroke: color-mix(in srgb, var(--c) 30%, #000); stroke-width: 2; }
  .track { fill: none; stroke: #0c0c0c; stroke-width: 6; }
  .ornament { fill: none; stroke: color-mix(in srgb, var(--c) 70%, #000); stroke-width: 2; stroke-dasharray: 1 5; stroke-linecap: round; }
  .ring { fill: none; stroke: var(--c); stroke-width: 6; }
  .icon { fill: color-mix(in srgb, var(--c) 25%, #ddd); opacity: 0.85; }
  .icon :global(.cut) { fill: color-mix(in srgb, var(--c) 45%, #121212); stroke: color-mix(in srgb, var(--c) 45%, #121212); stroke-width: 1.5; }
  .pct { font-size: 15px; color: #f1ece0; }
  .stats { display: grid; justify-items: center; font-size: 12px; line-height: 1.35; color: #a9a294; font-variant-numeric: tabular-nums; }
  .stats .xp { color: #6ee0a8; }
  .full .ring { stroke: #e9b949; }
  .full::after { opacity: 1; }
  @media (prefers-reduced-motion: no-preference) {
    .ring { transition: stroke-dasharray 0.6s cubic-bezier(0.2, 0.7, 0.3, 1), stroke 0.4s; }
      .pct, .tile { transition: color 0.4s, border-color 0.2s, box-shadow 0.2s; }
    .full::after { animation: glow 0.8s ease-out; }
    @keyframes glow { from { opacity: 0; transform: scaleX(0.4); } }
  }
  .full .pct { color: #ffd66b; }
  .full::after {
    content: ''; position: absolute; left: 15%; right: 15%; bottom: 2px; height: 14px; pointer-events: none;
    background: radial-gradient(ellipse at 50% 100%, rgba(255, 176, 40, 0.75), transparent 70%);
  }
</style>
