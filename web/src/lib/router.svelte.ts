/** A tiny router: the page follows location.pathname; links with data-link don't reload. */

class Route {
  path = $state(location.pathname);
  search = $state(location.search);
}

export const route = new Route();

export function go(to: string) {
  history.pushState(null, '', to);
  route.path = location.pathname;
  route.search = location.search;
  scrollTo(0, 0);
}

addEventListener('popstate', () => {
  route.path = location.pathname;
  route.search = location.search;
});

/** Same-site links navigate without reloading the page. */
addEventListener('click', (e) => {
  const a = (e.target as Element | null)?.closest?.('a');
  if (!a || a.target || e.ctrlKey || e.metaKey || e.shiftKey || e.button !== 0) return;
  const url = new URL(a.href, location.href);
  if (url.origin !== location.origin || url.pathname.startsWith('/api/')) return;
  e.preventDefault();
  go(url.pathname + url.search);
});
