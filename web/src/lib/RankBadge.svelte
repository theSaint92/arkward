<script lang="ts">
  /** The rank's trophy in its colour, with the rank's name underneath. Our own drawing. */
  let { name, color }: { name: string; color: string } = $props();
</script>

<div class="badge" style:--rc={color}>
  <svg viewBox="-30 -30 60 60" width="64" height="64" aria-hidden="true">
    <circle r="28" class="face" />
    <path class="cup" d="M-15 -18h30v8a15 15 0 0 1-30 0z M-15 -14h-6a6 6 0 0 0 6 10 M15 -14h6a6 6 0 0 1-6 10 M-4 6h8v8h-8z M-12 14h24v5h-24z" />
    <circle cy="-9" r="5" class="gem" />
  </svg>
  <span class="name">{name}</span>
</div>

<style>
  .badge { display: grid; justify-items: center; gap: 4px; min-width: 120px; }
  .face { fill: #1b1c1f; stroke: color-mix(in srgb, var(--rc) 45%, #3a3631); stroke-width: 2; }
  .cup { fill: color-mix(in srgb, var(--rc) 75%, #222); }
  .gem { fill: #fff; opacity: 0.8; }
  .name { color: var(--rc); font-family: Georgia, 'Times New Roman', serif; font-size: 16px; text-align: center; line-height: 1.2; }
</style>
