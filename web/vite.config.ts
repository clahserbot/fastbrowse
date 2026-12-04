import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// The production build is embedded into the Rust binary (`rust-embed`), so the
// output must be self-contained and use relative-free absolute asset URLs.
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2020',
    sourcemap: false,
    chunkSizeWarningLimit: 1500,
  },
  server: {
    proxy: {
      '/api': { target: 'http://127.0.0.1:8080', changeOrigin: true },
    },
  },
});
