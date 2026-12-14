import {
  Component,
  Suspense,
  useEffect,
  lazy,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import {
  applySeoHead,
  canonicalOrigin,
  detectInitialLocale,
  links,
  localeStorageKey,
  releaseVersion,
  type Locale,
  type SeoEntry,
} from "../shared";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkSlug from "remark-slug";
import rehypeHighlight from "rehype-highlight";
import { MDXProvider } from "@mdx-js/react";
import { sectionsByLocale } from "./navigation";
import Overview from "./md/en/overview.mdx";
import { mdxComponents } from "./mdx-components";
import "highlight.js/styles/github-dark.css";

const canonicalUrl = `${canonicalOrigin}/docs/`;

const seoCopy: Record<Locale, SeoEntry> = {
  en: {
    title: "Risso Agent Docs — DeepSeek-native terminal coding agent documentation",
    description:
      "Complete Risso Agent documentation: CLI reference, TUI commands, approval modes, goal mode, workflows, MCP integration, context management, and DeepSeek model configuration.",
    ogTitle: "Risso Agent Docs — Complete reference for the DeepSeek-native coding agent",
    ogDescription:
      "Explore every Risso Agent module: CLI flags, TUI sessions, approval modes, goal mode, workflows, MCP tools, context window, prefix cache, and the full configuration surface.",
    imageAlt: "Risso Agent terminal coding agent documentation preview",
    locale: "en_US",
  },
  zh: {
    title: "Risso Agent 文档 — DeepSeek 原生终端代码智能体参考",
    description:
      "完整的 Risso Agent 文档：CLI 参考、TUI 命令、审批模式、持久目标、工作流、MCP 集成、上下文管理、DeepSeek 模型配置等。",
    ogTitle: "Risso Agent 文档 — DeepSeek 原生代码智能体完整参考",
    ogDescription:
      "探索 Risso Agent 各个模块：CLI 参数、TUI 会话、审批模式、Goal 模式、Workflow、MCP 工具、上下文窗口、前缀缓存及完整配置项。",
    imageAlt: "Risso Agent 终端代码智能体文档预览",
    locale: "zh_CN",
  },
};

const navCopy: Record<
  Locale,
  {
    aria: { home: string; nav: string; language: string; langName: string };
    nav: { home: string; docs: string; changelog: string; install: string; github: string };
    brand: string;
  }
> = {
  en: {
    aria: { home: "Risso Agent home", nav: "Main navigation", language: "Language", langName: "English" },
    nav: { home: "Home", docs: "Docs", changelog: "Changelog", install: "Install", github: "GitHub" },
    brand: "Risso Agent",
  },
  zh: {
    aria: { home: "Risso Agent 首页", nav: "主导航", language: "语言", langName: "中文" },
    nav: { home: "首页", docs: "文档", changelog: "更新日志", install: "安装", github: "GitHub" },
    brand: "Risso Agent",
  },
};

const defaultLocale: Locale = "en";

const markdownPages = import.meta.glob<string>("./md/**/*.md", { query: "?raw", import: "default" });
const mdxPages = import.meta.glob<{ default: ComponentType }>(["./md/**/*.mdx", "!./md/en/overview.mdx"]);

const pages: Record<string, ComponentType> = { "./md/en/overview": Overview };
for (const [file, load] of Object.entries(markdownPages)) {
  pages[file.replace(/\.md$/, "")] = lazy(async () => {
    const text = await load();
    return { default: () => (
      <ReactMarkdown remarkPlugins={[remarkGfm, remarkSlug] as any} rehypePlugins={[rehypeHighlight] as any}>
        {text}
      </ReactMarkdown>
    ) };
  });
}
for (const [file, load] of Object.entries(mdxPages)) {
  pages[file.replace(/\.mdx$/, "")] = lazy(load);
}

function DocPage({ Page, heading }: { Page: ComponentType; heading?: string }) {
  useEffect(() => {
    if (!heading) {
      window.scrollTo(0, 0);
      return;
    }
    try {
      document.getElementById(decodeURIComponent(heading))?.scrollIntoView();
    } catch {
      // A malformed fragment has no heading target.
    }
  }, [Page, heading]);

  return <MDXProvider components={mdxComponents}><Page /></MDXProvider>;
}

class PageErrorBoundary extends Component<{ locale: Locale; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    if (this.state.failed) {
      const chinese = this.props.locale === "zh";
      return (
        <div role="alert">
          <p>{chinese ? "此页面未能加载。" : "This page didn't load."}</p>
          <button type="button" onClick={() => window.location.reload()}>
            {chinese ? "重新加载" : "Reload"}
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

function LoadingSkeleton({ locale }: { locale: Locale }) {
  return (
    <div className="docs-markdown">
      <div
        style={{
          padding: "2rem 0",
          color: "var(--faint)",
          fontSize: "0.875rem",
          textAlign: "center",
        }}
      >
        {locale === "zh" ? "加载中…" : "Loading…"}
      </div>
    </div>
  );
}

export default function Docs() {
  const [locale, setLocale] = useState<Locale>(() => detectInitialLocale() as Locale);
  const [route, setRoute] = useState(() => typeof window === "undefined" ? "overview" : window.location.hash.slice(1) || "overview");
  const [activeId, heading] = route.split("/", 2);
  const nav = sectionsByLocale[locale];
  const activeSection = nav.flatMap((group) => group.items).find((item) => item.id === activeId);

  useEffect(() => {
    const copy = seoCopy[locale] || seoCopy[defaultLocale];
    applySeoHead(locale, copy, canonicalUrl);
  }, [locale]);

  useEffect(() => {
    try {
      localStorage.setItem(localeStorageKey, locale);
    } catch {}
  }, [locale]);

  useEffect(() => {
    const readRoute = () => setRoute(window.location.hash.slice(1) || "overview");
    readRoute();
    window.addEventListener("hashchange", readRoute);
    return () => window.removeEventListener("hashchange", readRoute);
  }, []);

  const handleNavClick = (id: string) => {
    setRoute(id);
    if (window.location.hash !== `#${id}`) {
      window.history.replaceState(null, "", `#${id}`);
    }
  };

  const Page = activeSection && pages[`./md/${locale}/${activeSection.file}`];
  const pageTitle = locale === "zh" ? "Risso Agent 文档" : "Risso Agent Documentation";
  const t = navCopy[locale];

  return (
    <div className="docs-page">
      <header className="nav">
        <a className="brand" href={links.home} aria-label={t.aria.home}>
          <img className="brand-mark" src="/risso-mark.svg" alt="" aria-hidden="true" />
          <span>{t.brand}</span>
        </a>
        <div className="nav-actions">
          <nav aria-label={t.aria.nav}>
            <a href={links.home}>{t.nav.home}</a>
            <a href={links.docs}>{t.nav.docs}</a>
            <a href={`${links.home}#install`}>{t.nav.install}</a>
            <a href={links.changelog}>{t.nav.changelog}</a>
            <a className="nav-cta" href={links.github} rel="noreferrer">
              {t.nav.github}
            </a>
          </nav>
          <div className="locale-switch" role="group" aria-label={t.aria.language}>
            <button
              type="button"
              aria-pressed={locale === "en"}
              aria-label={navCopy.en.aria.langName}
              onClick={() => setLocale("en")}
            >
              EN
            </button>
            <button
              type="button"
              aria-pressed={locale === "zh"}
              aria-label={navCopy.zh.aria.langName}
              onClick={() => setLocale("zh")}
            >
              中文
            </button>
          </div>
        </div>
      </header>

      <div className="docs-layout">
        <aside className="docs-nav">
          {nav.map((group) => (
            <div className="docs-nav-group" key={group.label}>
              <div className="docs-nav-group-title">{group.label}</div>
              <ul className="docs-nav-items">
                {group.items.map((item) => (
                  <li key={item.id}>
                    <a
                      href={`#${item.id}`}
                      className={
                        "docs-nav-link" + (activeId === item.id ? " is-active" : "")
                      }
                      onClick={(e) => {
                        e.preventDefault();
                        handleNavClick(item.id);
                      }}
                    >
                      {item.title}
                    </a>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </aside>

        <main className="docs-main">
          <div className="docs-content">
            <h1 className="docs-page-title">
              {pageTitle} <span className="docs-version">{releaseVersion}</span>
            </h1>
            <div className="docs-markdown">
              <PageErrorBoundary key={`${locale}/${activeId}`} locale={locale}>
                <Suspense fallback={<LoadingSkeleton locale={locale} />}>
                  {Page ? <DocPage Page={Page} heading={heading} /> : <p>Section not found.</p>}
                </Suspense>
              </PageErrorBoundary>
            </div>
          </div>
        </main>
      </div>
    </div>
  );
}
