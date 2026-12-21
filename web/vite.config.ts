import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// The Rust server serves build/ (see crates/arkward-server). In development, `npm run dev`
// proxies the API and icons to a local server on port 8740.
export default defineConfig({
  plugins: [svelte()],
  server: {
    port: 5174,
    proxy: { '/api': 'http://127.0.0.1:8740', '/icons': 'http://127.0.0.1:8740' }
  },
  build: { outDir: 'build', target: 'es2022', emptyOutDir: true }
});
