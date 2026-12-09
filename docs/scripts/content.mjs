import { marked } from "marked";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";

const from = "content";
const to = join("dist", "content");
await mkdir(to, { recursive: true });
for (const file of (await readdir(from)).filter((f) => f.endsWith(".md"))) {
  const html = marked.parse(await readFile(join(from, file), "utf8"));
  await writeFile(join(to, `${basename(file, ".md")}.html`), html);
}
