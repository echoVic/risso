import { readFileSync, readdirSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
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

export function checkDocsLinks(routes, sources, homepageLinks = []) {
  const pages = new Map([...sources].map(([file, source]) => [file, inspect(source, file.endsWith(".mdx") ? "mdx" : "md")]));
  const destinations = new Map();
  const failures = [];
  let checked = 0;
  for (const { id, file } of routes) {
    const page = pages.get(`${file}.mdx`) ?? pages.get(`${file}.md`);
    if (page) destinations.set(id, page);
    else failures.push(`#${id} points to missing documentation page ${file}`);
  }
  for (const [file, { links }] of [...pages, ["App.tsx", { links: homepageLinks }]]) {
    for (const href of links) {
      const destination = typeof href === "string" ? href : "";
      const url = URL.parse(destination, `${origin}/docs/`);
      if (url && /^(?:https?:|mailto:)/.test(url.protocol) && !/^(?:www\.)?rissoagent\.dev$/.test(url.hostname)) continue;
      // The docs also link to the canonical homepage.
      if (destination === `${origin}/`) continue;
      const route = destination.match(/^(?:(?:https:\/\/(?:www\.)?rissoagent\.dev)?\/docs\/?)?#([^/]+)(?:\/([^/]+))?$/);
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

export function homepageDocsLinks(source) {
  const literals = [...source.matchAll(/["']((?:\/docs(?:[\/#][^"']*)?|https?:\/\/(?:www\.)?rissoagent\.dev\/docs[^"']*))["']/g)]
    .map(([, href]) => href);
  const templates = [...source.matchAll(/`\$\{links\.docs\}([^`]+)`/g)]
    .map(([, suffix]) => `/docs/${suffix}`);
  return [...literals, ...templates];
}

if (process.argv[1] && realpathSync(fileURLToPath(import.meta.url)) === realpathSync(process.argv[1])) {
  let checked = 0;
  const failures = [];
  const homepageLinks = homepageDocsLinks(readFileSync(new URL("../src/App.tsx", import.meta.url), "utf8"));
  let unresolvedHomepage;
  for (const [locale, nav] of Object.entries(sectionsByLocale)) {
    const dir = new URL(`../src/docs/md/${locale}/`, import.meta.url);
    const sources = readdirSync(dir).filter((file) => /\.mdx?$/.test(file))
      .map((file) => [file, readFileSync(new URL(file, dir), "utf8")]);
    const result = checkDocsLinks(nav.flatMap((group) => group.items), sources, homepageLinks);
    checked += result.checked;
    const homepageFailures = new Set(result.failures.filter((failure) => failure.startsWith("App.tsx:")));
    unresolvedHomepage = unresolvedHomepage === undefined ? homepageFailures
      : unresolvedHomepage.intersection(homepageFailures);
    failures.push(...result.failures.filter((failure) => !failure.startsWith("App.tsx:")).map((failure) => `${locale}/${failure}`));
  }
  failures.push(...unresolvedHomepage);
  if (failures.length) throw new Error(failures.join("\n"));
  console.log(`Documentation links verified: ${checked} (including homepage links)`);
}
