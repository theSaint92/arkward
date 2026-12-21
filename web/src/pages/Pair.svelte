<script lang="ts">
  import { approvePair, loginUrl, pairInfo, type Me } from '../lib/api';
  import { route } from '../lib/router.svelte';

  let { user }: { user: Me | null | undefined } = $props();
  const code = new URLSearchParams(route.search).get('code') ?? '';

  let info = $state<{ code: string; device_name: string } | null>(null);
  let phase = $state<'loading' | 'ask' | 'done' | 'error'>('loading');
  let why = $state('');

  $effect(() => {
    if (user === null) location.href = loginUrl(`/pair?code=${encodeURIComponent(code)}`);
    if (!user) return;
    pairInfo(code).then(
      (p) => {
        if (p.approved) fail('It has already been approved.');
        else {
          info = p;
          phase = 'ask';
        }
      },
      () => fail('It is unknown or expired: codes last 10 minutes.')
    );
  });

  function fail(text: string) {
    why = text;
    phase = 'error';
  }

  async function approve() {
    try {
      await approvePair(code);
      phase = 'done';
    } catch {
      fail('It expired or was approved meanwhile.');
    }
  }
</script>

<section class="card">
  {#if phase === 'loading'}
    <p class="muted">Checking the code…</p>
  {:else if phase === 'ask' && info && user}
    <h1>Link a PC</h1>
    <p><b>{info.device_name}</b> wants to upload achievements to your account ({user.name}). Approve only if Arkward Companion on your PC shows this same code:</p>
    <div class="code">{info.code}</div>
    <p><button class="btn gold" onclick={approve}>Approve</button></p>
  {:else if phase === 'done'}
    <h1 class="ok">Linked</h1>
    <p class="muted">Go back to Arkward Companion: it connects within a few seconds. It asks before uploading each roster.</p>
    <p><a class="btn gold" href="/account">Your account</a></p>
  {:else}
    <h1 class="warn">This code doesn't work</h1>
    <p class="muted">{why} In Arkward Companion, click <b>Link to arkward.lol</b> again for a new code.</p>
  {/if}
</section>

<style>
  section { display: grid; gap: 12px; max-width: 560px; }
  .code { font: 600 34px/1.2 ui-monospace, Consolas, monospace; letter-spacing: 3px; color: var(--gold-text); }
  .ok { color: var(--ok); }
  .warn { color: var(--warn); }
</style>
