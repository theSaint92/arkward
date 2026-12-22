<script lang="ts">
  import { me, loginUrl, type Me } from './lib/api';
  import { route } from './lib/router.svelte';
  import Home from './pages/Home.svelte';
  import RosterPage from './pages/RosterPage.svelte';
  import Account from './pages/Account.svelte';
  import Pair from './pages/Pair.svelte';
  import Leaderboard from './pages/Leaderboard.svelte';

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
      <a class={['navlink', { here: route.path === '/leaderboard' }]} href="/leaderboard">Leaderboard</a>
      <a class="gh" href="https://github.com/theSaint92/arkward" target="_blank" rel="noopener" aria-label="Arkward on GitHub">
        <svg viewBox="0 0 16 16" width="18" height="18" aria-hidden="true"><path fill="currentColor" d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z"/></svg>
        <span>GitHub</span>
      </a>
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
  {:else if route.path === '/leaderboard'}
    <Leaderboard {user} />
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
  nav { display: flex; align-items: center; gap: 12px; }
  .navlink { color: var(--soft); font-weight: 600; text-decoration: none; padding: 8px 4px; }
  .navlink:hover, .navlink.here { color: var(--gold-text); }
  .gh { display: inline-flex; align-items: center; gap: 8px; min-height: 40px; padding: 0 14px; border: 1px solid var(--edge);
        border-radius: 999px; background: var(--bg); color: var(--soft); font-size: 14px; font-weight: 600; text-decoration: none; }
  .gh:hover { border-color: var(--gold); color: var(--gold-text); background: color-mix(in srgb, var(--gold) 8%, var(--bg)); }
  .gh:focus-visible { outline: 2px solid var(--gold); outline-offset: 2px; }
  @media (max-width: 560px) { .gh { padding: 0 11px; } .gh span { display: none; } }
  @media (prefers-reduced-motion: no-preference) { .gh { transition: border-color 0.15s, color 0.15s, background 0.15s; } }
  .who { display: flex; align-items: center; gap: 8px; color: var(--text); text-decoration: none; }
  .who img { border-radius: 50%; }
  main { padding-top: 28px; padding-bottom: 40px; min-height: 70vh; }
  .notfound { display: grid; gap: 8px; }
  footer { padding-bottom: 32px; }
</style>
