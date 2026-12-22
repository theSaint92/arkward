<script lang="ts">
  /** A number that counts to its new value when it changes (instantly with reduced motion). */
  import { Tween, prefersReducedMotion } from 'svelte/motion';
  import { cubicOut } from 'svelte/easing';

  let { value, suffix = '' }: { value: number; suffix?: string } = $props();
  const shown = new Tween(0, { duration: 0 });
  $effect(() => {
    shown.set(value, { duration: prefersReducedMotion.current ? 0 : 600, easing: cubicOut });
  });
</script>

{Math.round(shown.current).toLocaleString('en-US')}{suffix}
