// The MCP App view (mcp-app.html): one self-contained HTML file, since a host loads it from a
// resource with no way to fetch further files. Built after the main UI into the same dist/.

import preact from "@preact/preset-vite";
import { defineConfig, type Plugin } from "vite";

/** Inlines every emitted JS and CSS file into the HTML and drops them from the output. */
function singleFile(): Plugin {
  return {
    name: "tiny-eye-single-file",
    enforce: "post",
    generateBundle(_, bundle) {
      const html = Object.values(bundle).find(f => f.type === "asset" && f.fileName.endsWith(".html"));
      if (html?.type !== "asset") return;
      let text = String(html.source);
      for (const [name, f] of Object.entries(bundle)) {
        const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        if (f.type === "chunk" && name.endsWith(".js")) {
          const code = f.code.replace(/<\/script/gi, "<\\/script");
          text = text.replace(
            new RegExp(`<script[^>]*src="[^"]*${escaped}"[^>]*></script>`),
            () => `<script type="module">${code}</script>`,
          );
          delete bundle[name];
        } else if (f.type === "asset" && name.endsWith(".css")) {
          text = text.replace(new RegExp(`<link[^>]*href="[^"]*${escaped}"[^>]*>`), () => `<style>${String(f.source)}</style>`);
          delete bundle[name];
        }
      }
      if (/<script[^>]*\ssrc=|<link[^>]*stylesheet/.test(text)) this.error("mcp-app.html still references an external file");
      html.source = text;
    },
  };
}

export default defineConfig({
  plugins: [preact(), singleFile()],
  base: "./",
  build: {
    outDir: "dist",
    emptyOutDir: false,
    assetsInlineLimit: Number.MAX_SAFE_INTEGER,
    cssCodeSplit: false,
    modulePreload: false,
    chunkSizeWarningLimit: 800,
    rollupOptions: { input: "mcp-app.html", output: { codeSplitting: false } },
  },
});
