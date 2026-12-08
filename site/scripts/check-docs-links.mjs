import { readFileSync, readdirSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { createProcessor } from "@mdx-js/mdx";
import remarkGfm from "remark-gfm";
import remarkSlug from "remark-slug";
import { sectionsByLocale } from "../src/docs/navigation.ts";

const origin = "https://rissoagent.dev";

function inspect(source, format) {
  const headings = new Set();
  const links = [];
  function visit(node) {
    if (node.type === "heading") headings.add(node.data?.id);
    if (node.type === "link" || node.type === "definition") links.push(node.url);
    for (const attribute of node.attributes ?? []) {
      if (attribute.type === "mdxJsxAttribute" && attribute.name === "href") {
        const value = attribute.value;
        links.push(typeof value === "string" ? value : value?.data?.estree?.body[0]?.expression?.value);
      }
    }
    for (const child of node.children ?? []) visit(child);
  }
  const processor = createProcessor({ format, remarkPlugins: [remarkGfm, remarkSlug, () => visit] });
  processor.runSync(processor.parse(source));
  return { headings, links };
}

export function checkDocsLinks(routes, sources) {
  const pages = new Map([...sources].map(([file, source]) => [file, inspect(source, file.endsWith(".mdx") ? "mdx" : "md")]));
  const destinations = new Map();
  const failures = [];
  let checked = 0;
  for (const { id, file } of routes) {
    const page = pages.get(`${file}.mdx`) ?? pages.get(`${file}.md`);
    if (page) destinations.set(id, page);
    else failures.push(`#${id} points to missing documentation page ${file}`);
  }
  for (const [file, { links }] of pages) {
    for (const href of links) {
      const destination = typeof href === "string" ? href : "";
      const url = URL.parse(destination, `${origin}/docs/`);
      if (url && /^(?:https?:|mailto:)/.test(url.protocol) && url.hostname !== "rissoagent.dev") continue;
      // The docs also link to the canonical homepage.
      if (destination === `${origin}/`) continue;
      const route = destination.match(/^(?:(?:https:\/\/rissoagent\.dev)?\/docs\/?)?#([^/]+)(?:\/([^/]+))?$/);
      if (route) {
        const [, id, heading] = route;
        const page = destinations.get(id);
        try {
          if (page && (!heading || page.headings.has(decodeURIComponent(heading)))) {
            checked++;
            continue;
          }
        } catch {
          // Invalid percent encoding is reported as an unresolved link.
        }
      }
      failures.push(`${file}: unresolved documentation link ${href ?? "(non-literal href)"}`);
    }
  }
  return { checked, failures };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let checked = 0;
  const failures = [];
  for (const [locale, nav] of Object.entries(sectionsByLocale)) {
    const dir = new URL(`../src/docs/md/${locale}/`, import.meta.url);
    const sources = readdirSync(dir).filter((file) => /\.mdx?$/.test(file))
      .map((file) => [file, readFileSync(new URL(file, dir), "utf8")]);
    const result = checkDocsLinks(nav.flatMap((group) => group.items), sources);
    checked += result.checked;
    failures.push(...result.failures.map((failure) => `${locale}/${failure}`));
  }
  if (failures.length) throw new Error(failures.join("\n"));
  console.log(`Documentation links verified: ${checked}`);
}
