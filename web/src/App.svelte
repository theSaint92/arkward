<script lang="ts">
  import { me, loginUrl, type Me } from './lib/api';
  import { route } from './lib/router.svelte';
  import Home from './pages/Home.svelte';
  import RosterPage from './pages/RosterPage.svelte';
  import Account from './pages/Account.svelte';
  import Pair from './pages/Pair.svelte';

  let user = $state<Me | null | undefined>(undefined);
  me().then((m) => (user = m), () => (user = null));

  /** /roster/<number or character name> */
  const rosterKey = $derived.by(() => {
    const m = route.path.match(/^\/roster\/([^/]+)\/?$/)?.[1];
    try {
      return m ? decodeURIComponent(m) : undefined;
    } catch {
      return undefined;
    }
  });
</script>

<header>
  <div class="wrap bar">
    <a class="brand" href="/"><img src="/logo.svg" width="25" height="32" alt="" />Arkward</a>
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
  {:else if rosterKey}
    {#key rosterKey}<RosterPage id={rosterKey} />{/key}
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
