import { marked } from "marked";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import { highlight } from "../web/Site/Highlight.js";

const esc = (s) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

marked.use({
  renderer: {
    code({ text, lang }) {
      const cleanLang = (lang || "").trim().split(/\s+/)[0] || "text";
      const cls = cleanLang !== "text" ? ` class="language-${esc(cleanLang)}"` : "";
      const body = highlight(cleanLang)(text);
      return `<div class="code-frame"><div class="code-bar"><span class="code-lang">${esc(cleanLang)}</span></div><pre class="code-pre"><code${cls}>${body}</code></pre></div>\n`;
    },
  },
});

const from = "content";
const to = join("dist", "content");
await mkdir(to, { recursive: true });
for (const file of (await readdir(from)).filter((f) => f.endsWith(".md"))) {
  const html = marked.parse(await readFile(join(from, file), "utf8"));
  await writeFile(join(to, `${basename(file, ".md")}.html`), html);
}
