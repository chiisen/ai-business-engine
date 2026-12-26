export default {
  build: { assetsInlineLimit: path => path.endsWith(".woff2") ? true : undefined, rollupOptions: { output: { entryFileNames: 'app.js', assetFileNames: 'app.[ext]' } } }
}
