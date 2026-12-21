<script lang="ts">
  /** The game's grade gem: a small hexagon before the name, grey, green or blue. */
  let { grade }: { grade: number | null | undefined } = $props();
  const NAMES = ['Normal', 'Uncommon', 'Rare'];
  const name = $derived(grade == null ? null : (NAMES[grade] ?? `Grade ${grade}`));
</script>

{#if name}
  <svg class="gem g{grade}" viewBox="0 0 16 16" width="14" height="14" role="img" aria-label={name}>
    <title>{name}</title>
    <!-- The cube-like gem: a hexagon with a lit top face and a darker right face. -->
    <polygon class="body" points="8,1 14.5,4.75 14.5,11.25 8,15 1.5,11.25 1.5,4.75" />
    <polygon class="top" points="8,1 14.5,4.75 8,8.5 1.5,4.75" />
    <polygon class="side" points="8,8.5 14.5,4.75 14.5,11.25 8,15" />
  </svg>
{/if}

<style>
  .gem { flex: none; vertical-align: -2px; }
  .g0 { --c: #b9bec7; --hi: #e9ecf0; --lo: #7d838d; }
  .g1 { --c: #79c63a; --hi: #c4f08c; --lo: #4a8a1c; }
  .g2 { --c: #2fa8f0; --hi: #9ad8ff; --lo: #1b6fb0; }
  .body { fill: var(--c, #888); }
  .top { fill: var(--hi, #bbb); }
  .side { fill: var(--lo, #555); }
</style>
