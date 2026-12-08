import { readFileSync, readdirSync } from "node:fs";
import GithubSlugger from "github-slugger";

const docs = new URL("../src/docs/", import.meta.url);
const router = readFileSync(new URL("Docs.tsx", docs), "utf8");
const failures = [];
let checked = 0;

for (const [locale, nav] of [["en", "navEn"], ["zh", "navZh"]]) {
  const navSource = router.match(new RegExp(`const ${nav}:[\\s\\S]*?\\n\\];`))?.[0] ?? "";
  const routes = new Map([...navSource.matchAll(/\{ id: "([^"]+)", title: "[^"]+", file: "([^"]+)" \}/g)]
    .map(([, id, file]) => [id, file]));
  if (routes.size === 0) failures.push(`${locale}: no documentation routes`);
  const pages = new Map();
  const dir = new URL(`md/${locale}/`, docs);
  for (const file of readdirSync(dir).filter((name) => /\.mdx?$/.test(name))) {
    const source = readFileSync(new URL(file, dir), "utf8").replace(/^(`{3,}|~{3,}).*\n[\s\S]*?^\1[ \t]*$/gm, "");
    const slugger = new GithubSlugger();
    const headings = new Set([...source.matchAll(/^#{1,6}\s+(.+)$/gm)]
      .map(([, title]) => slugger.slug(title.replaceAll("`", ""))));
    pages.set(file.replace(/\.mdx?$/, ""), { source, headings, file });
  }
  for (const [id, page] of routes) {
    if (!pages.has(page)) failures.push(`${locale}: #${id} points to missing page ${page}`);
  }
  for (const { source, file } of pages.values()) {
    for (const match of source.matchAll(/\]\(<?([^\s)>]+)>?\)|href=["']([^"']+)["']/g)) {
      const href = match[1] ?? match[2];
      const hash = href.match(/^(?:\/docs\/)?#([^/]+)(?:\/([^/]+))?$/);
      if (hash) {
        checked += 1;
        const [, id, heading] = hash;
        const target = pages.get(routes.get(id));
        if (target && (!heading || target.headings.has(decodeURIComponent(heading)))) continue;
      } else if (!/^\.{0,2}\/?[^/][^:]*\.mdx?(?:[#?].*)?$/.test(href) && !/^\/docs\/.+/.test(href)) {
        continue;
      }
      failures.push(`${locale}/${file}: unresolved documentation link ${href}`);
    }
  }
}

if (failures.length) throw new Error(failures.join("\n"));
console.log(`Documentation links verified: ${checked}`);
