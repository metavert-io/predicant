import { CaretDown, FileText } from "@phosphor-icons/react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type AnchorHTMLAttributes, type MouseEvent } from "react";
import Markdown, { type Components } from "react-markdown";
import { useSearchParams } from "react-router";
import remarkGfm from "remark-gfm";
// The paper's source of truth lives in docs/; it is read at build time, so edits there need no code change.
import source from "../../../docs/WHITEPAPER.md?raw";
import { figureSize, parseFrontMatter, remarkPaper } from "../lib/paper";
import { scrollToSection } from "../lib/scroll";

const { meta, body } = parseFrontMatter(source);

/** The shareable route for a section; clicks scroll instead of navigating. */
const sectionHref = (id: string) => `#/whitepaper?section=${encodeURIComponent(id)}`;

function PaperLink({ href = "", children, className, ...rest }: AnchorHTMLAttributes<HTMLAnchorElement>) {
  if (href.startsWith("#")) {
    const id = decodeURIComponent(href.slice(1));
    return (
      <a
        {...rest}
        href={sectionHref(id)}
        className={className ?? "link"}
        onClick={(e: MouseEvent<HTMLAnchorElement>) => {
          if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
          if (scrollToSection(id)) e.preventDefault();
        }}
      >
        {children}
      </a>
    );
  }
  const external = /^(https?:)?\/\//i.test(href);
  return (
    <a {...rest} href={href} className={className ?? "link"} {...(external ? { target: "_blank", rel: "noopener noreferrer" } : {})}>
      {children}
    </a>
  );
}

// Figures live next to the paper (docs/figures) so they also show on GitHub; Vite bundles them here.
const FIGURES = import.meta.glob("../../../docs/figures/*.svg", { query: "?url", import: "default", eager: true }) as Record<string, string>;
const figureUrl = (src = "") => FIGURES[`../../../docs/figures/${src.replace(/^\.?\/?figures\//, "")}`] ?? src;
// Each figure's size from its viewBox, so the page keeps its room before a lazy figure loads (no jump).
const FIGURE_SOURCES = import.meta.glob("../../../docs/figures/*.svg", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const figureDims = (src = "") => {
  const svg = FIGURE_SOURCES[`../../../docs/figures/${src.replace(/^\.?\/?figures\//, "")}`];
  return svg ? figureSize(svg) : null;
};

const components: Components = {
  a: ({ node: _node, ...props }) => <PaperLink {...props} />,
  // A paragraph that starts with an image is a figure; the italic line after it is the caption.
  p: ({ node, children, ...props }) => {
    const first = node?.children.find((c) => c.type !== "text" || c.value.trim() !== "");
    if (first && first.type === "element" && first.tagName === "img") return <figure className="paper-figure">{children}</figure>;
    return <p {...props}>{children}</p>;
  },
  img: ({ node: _node, src, alt, ...props }) => {
    const url = figureUrl(typeof src === "string" ? src : "");
    const size = figureDims(typeof src === "string" ? src : "");
    return (
      <a href={url} target="_blank" rel="noopener noreferrer" className="paper-figure__img" aria-label={`${alt ?? "Figure"} (opens full size)`}>
        <img {...props} src={url} alt={alt ?? ""} loading="lazy" decoding="async" {...(size ?? {})} />
      </a>
    );
  },
  table: ({ node: _node, ...props }) => (
    <div className="paper-table" role="region" aria-label="Table" tabIndex={0}>
      <table {...props} />
    </div>
  ),
};

type TocItem = { id: string; text: string };

export function WhitepaperPage() {
  const article = useRef<HTMLDivElement>(null);
  const [toc, setToc] = useState<TocItem[]>([]);
  const [active, setActive] = useState<string>("");
  const [open, setOpen] = useState(false);
  const [params] = useSearchParams();
  const section = params.get("section");

  // The contents list is read from the rendered ## headings, so it always matches the paper.
  useLayoutEffect(() => {
    const heads = Array.from(article.current?.querySelectorAll<HTMLHeadingElement>("h2[id]") ?? []);
    setToc(heads.map((h) => ({ id: h.id, text: h.textContent ?? "" })));
  }, []);

  // Highlight the section being read: the last ## heading above the reading line.
  useEffect(() => {
    const heads = Array.from(article.current?.querySelectorAll<HTMLHeadingElement>("h2[id]") ?? []);
    if (!heads.length) return;
    let frame = 0;
    const update = () => {
      frame = 0;
      const line = 140;
      let current = "";
      for (const h of heads) {
        if (h.getBoundingClientRect().top <= line) current = h.id;
        else break;
      }
      setActive(current);
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(update);
    };
    update();
    window.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("resize", onScroll);
    return () => {
      window.removeEventListener("scroll", onScroll);
      window.removeEventListener("resize", onScroll);
      if (frame) cancelAnimationFrame(frame);
    };
  }, []);

  // A shared link (?section=id) opens at that section, after the layout's scroll to top.
  useEffect(() => {
    if (!section) return;
    const t = window.setTimeout(() => scrollToSection(section, false), 60);
    return () => window.clearTimeout(t);
  }, [section]);

  const paper = useMemo(
    () => (
      <Markdown remarkPlugins={[remarkGfm, remarkPaper]} components={components}>
        {body}
      </Markdown>
    ),
    [],
  );

  const tocLinks = (onPick?: () => void) => (
    <ol className="grid gap-0.5">
      {toc.map((item) => (
        <li key={item.id}>
          <a
            href={sectionHref(item.id)}
            className="toc-link"
            aria-current={active === item.id ? "location" : undefined}
            onClick={(e) => {
              if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
              e.preventDefault();
              if (onPick) {
                // Close the mobile list first, then scroll once the layout above the paper has settled.
                onPick();
                requestAnimationFrame(() => scrollToSection(item.id));
              } else scrollToSection(item.id);
            }}
          >
            {item.text}
          </a>
        </li>
      ))}
    </ol>
  );

  return (
    <div className="wrap pb-8 pt-10 lg:grid lg:grid-cols-[220px_minmax(0,1fr)] lg:gap-16 xl:grid-cols-[240px_minmax(0,1fr)] xl:gap-24">
      <aside className="hidden lg:block" aria-label="Contents">
        <nav className="sticky top-[104px] max-h-[calc(100vh-136px)] overflow-y-auto pb-6">
          <p className="label mb-3">Contents</p>
          {tocLinks()}
        </nav>
      </aside>

      <div className="min-w-0">
        <header className="enter max-w-[820px]">
          <p className="label flex items-center gap-2">
            <FileText size={16} aria-hidden /> White paper
          </p>
          <h1 className="mt-3 text-[36px] leading-[1.08] sm:text-[52px]">{meta.title ?? "Predicant white paper"}</h1>
          {meta.subtitle && <p className="mt-5 max-w-[60ch] text-[20px] leading-snug text-soft">{meta.subtitle}</p>}
          {(meta.byline || meta.version) && (
            <p className="mt-6 flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-line pt-4 text-[15px]">
              {meta.byline && <span className="text-ink">{meta.byline}</span>}
              {meta.byline && meta.version && (
                <span className="hidden text-muted sm:inline" aria-hidden>
                  ·
                </span>
              )}
              {meta.version && <span className="text-muted">{meta.version}</span>}
            </p>
          )}
        </header>

        {toc.length > 0 && (
          <div className="card mt-8 lg:hidden">
            <button type="button" className="flex min-h-[52px] w-full items-center justify-between px-5 text-left text-[16px] font-medium" aria-expanded={open} aria-controls="paper-toc" onClick={() => setOpen((o) => !o)}>
              Contents
              <CaretDown size={18} aria-hidden style={{ transform: open ? "rotate(180deg)" : undefined, transition: "transform 150ms var(--ease)" }} />
            </button>
            <nav id="paper-toc" hidden={!open} className="border-t border-line px-3 py-3" aria-label="Contents">
              {tocLinks(() => setOpen(false))}
            </nav>
          </div>
        )}

        <article ref={article} className="paper mt-10">
          {paper}
        </article>
      </div>
    </div>
  );
}
