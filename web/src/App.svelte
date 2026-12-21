<script lang="ts">
  import { me, loginUrl, type Me } from './lib/api';
  import { route } from './lib/router.svelte';
  import Home from './pages/Home.svelte';
  import RosterPage from './pages/RosterPage.svelte';
  import Account from './pages/Account.svelte';
  import Pair from './pages/Pair.svelte';

  let user = $state<Me | null | undefined>(undefined);
  me().then((m) => (user = m), () => (user = null));

  const rosterId = $derived(Number(route.path.match(/^\/roster\/(\d+)\/?$/)?.[1] ?? NaN));
</script>

<header>
  <div class="wrap bar">
    <a class="brand" href="/"><img src="/boat.svg" width="28" height="28" alt="" />Arkward</a>
    <nav>
      {#if user}
        <a href="/account" class="who">
          {#if user.avatar}<img src={user.avatar} width="28" height="28" alt="" />{/if}{user.name}
        </a>
      {:else if user === null}
        <a class="btn gold" href={loginUrl()}>Log in with Discord</a>
      {/if}
    </nav>
  </div>
</header>

<main class="wrap">
  {#if route.path === '/'}
    <Home {user} />
  {:else if !Number.isNaN(rosterId)}
    {#key rosterId}<RosterPage id={rosterId} />{/key}
  {:else if route.path === '/account'}
    <Account {user} />
  {:else if route.path === '/pair'}
    <Pair {user} />
  {:else}
    <section class="card notfound">
      <h1>Page not found</h1>
      <p class="muted">Nothing lives at {route.path}. <a href="/">Back to the start</a></p>
    </section>
  {/if}
</main>

<footer class="wrap muted small">
  Arkward is a fan project, not affiliated with Smilegate or Amazon Games. Achievement names and icons from
  <a href="https://lostarkcodex.com" rel="noopener">lostarkcodex.com</a>.
</footer>

<style>
  header { border-bottom: 1px solid var(--line); background: var(--panel); }
  .bar { display: flex; align-items: center; gap: 16px; min-height: 60px; }
  .brand { display: flex; align-items: center; gap: 10px; font-size: 19px; font-weight: 700; color: var(--text); text-decoration: none; flex: 1; }
  .who { display: flex; align-items: center; gap: 8px; color: var(--text); text-decoration: none; }
  .who img { border-radius: 50%; }
  main { padding-top: 28px; padding-bottom: 40px; min-height: 70vh; }
  .notfound { display: grid; gap: 8px; }
  footer { padding-bottom: 32px; }
</style>
