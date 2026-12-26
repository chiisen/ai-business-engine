export default {
  build: { assetsInlineLimit: 2000000, rollupOptions: { output: { entryFileNames: 'app.js', assetFileNames: 'app.[ext]' } } }
}
