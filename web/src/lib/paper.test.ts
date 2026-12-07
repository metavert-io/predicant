import { readFileSync } from "node:fs";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { describe, expect, it } from "vitest";
import { figureSize, parseFrontMatter, remarkPaper, slugify } from "./paper";

const render = (md: string) => renderToStaticMarkup(createElement(Markdown, { remarkPlugins: [remarkGfm, remarkPaper] }, md));

describe("parseFrontMatter", () => {
  it("reads quoted and bare values and returns the body", () => {
    const { meta, body } = parseFrontMatter('---\ntitle: "A: B"\nbyline: Jon\nversion: \'1.0\'\n---\n\n> quote\n');
    expect(meta).toEqual({ title: "A: B", byline: "Jon", version: "1.0" });
    expect(body).toBe("\n> quote\n");
  });

  it("leaves a file without front matter alone", () => {
    expect(parseFrontMatter("# Title\n")).toEqual({ meta: {}, body: "# Title\n" });
  });
});

describe("slugify", () => {
  it("makes stable ids", () => {
    expect(slugify("4.6 Settlement by web witnesses")).toBe("46-settlement-by-web-witnesses");
    expect(slugify("1. Who decides what happened?")).toBe("1-who-decides-what-happened");
    expect(slugify("¿?")).toBe("section");
  });
});

describe("remarkPaper", () => {
  const md = [
    "> An epigraph",
    ">",
    "> — Someone",
    "",
    "## Abstract",
    "",
    "Text cites [2] and [1, 3] but not `[4]`.",
    "",
    "## Abstract",
    "",
    "## References",
    "",
    "1. One https://example.org/a",
    "2. Two",
    "3. Three",
    "",
    "## Legal Notices",
    "",
    "#### Small print",
    "",
    "Words.",
  ].join("\n");
  const html = render(md);

  it("marks the opening blockquote as the epigraph", () => {
    expect(html).toContain('<blockquote class="epigraph">');
  });

  it("gives headings unique ids", () => {
    expect(html).toContain('<h2 id="abstract">');
    expect(html).toContain('<h2 id="abstract-2">');
    expect(html).toContain('<h4 id="small-print">');
  });

  it("links citations to reference items, but not inside code", () => {
    expect(html).toContain('<a href="#ref-2" class="cite" aria-label="Reference 2">[2]</a>');
    expect(html).toContain('[<a href="#ref-1" class="cite" aria-label="Reference 1">1</a>, <a href="#ref-3"');
    expect(html).toContain("<code>[4]</code>");
    expect(html).toContain('<li id="ref-3">');
  });

  it("autolinks bare URLs in references", () => {
    expect(html).toContain('<a href="https://example.org/a">https://example.org/a</a>');
  });

  it("wraps the legal notices in their own section", () => {
    expect(html).toMatch(/<section class="paper-legal"><h2 id="legal-notices">Legal Notices<\/h2>[\s\S]*Words\.[\s\S]*<\/section>$/);
  });

  it("renders the real white paper (its contents may change; only the shape is checked)", () => {
    const { meta, body } = parseFrontMatter(readFileSync(new URL("../../../docs/WHITEPAPER.md", import.meta.url), "utf8"));
    expect(meta.title).toBeTruthy();
    expect(render(body)).toMatch(/<h2 id="[a-z0-9-]+">/);
  });
});

describe("footnotes", () => {
  const html = render(
    [
      "## Text",
      "",
      "A claim [1].¹ A power of ten, 10⁹, and a marker with no note².",
      "",
      "Said again¹.",
      "",
      "## References",
      "",
      "1. One",
      "",
      "## Notes",
      "",
      "¹ The story behind it.",
      "",
      "Another note line.",
      "",
      "## Legal Notices",
      "",
      "Words¹.",
    ].join("\n"),
  );

  it("links a marker to its note, and the note back to the first marker", () => {
    expect(html).toContain('.<a href="#note-1" class="note-mark" aria-label="Note 1" id="note-ref-1">¹</a> A power');
    expect(html).toContain('<p class="paper-note" id="note-1"><a href="#note-ref-1" class="note-mark" aria-label="Note 1: back to the text">¹</a> The story behind it.</p>');
    // A second marker links to the note but doesn't take the id.
    expect(html).toContain('Said again<a href="#note-1" class="note-mark" aria-label="Note 1">¹</a>.');
  });

  it("leaves powers, markers without a note and text after the notes alone", () => {
    expect(html).toContain("10⁹");
    expect(html).toContain("no note².");
    expect(html).toContain("Words¹.");
  });

  it("sets the notes in the references' smaller type", () => {
    expect(html).toContain('<p class="paper-note">Another note line.</p>');
  });

  it("links the real white paper's note both ways", () => {
    const { body } = parseFrontMatter(readFileSync(new URL("../../../docs/WHITEPAPER.md", import.meta.url), "utf8"));
    const real = render(body);
    if (!/^## Notes$/m.test(body)) return;
    expect(real).toContain('id="note-ref-1"');
    expect(real).toContain('id="note-1"');
    expect(real).toContain("10⁹");
  });
});

describe("figureSize", () => {
  it("reads the size from the viewBox", () => {
    expect(figureSize('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 720 352" width="720">')).toEqual({ width: 720, height: 352 });
    expect(figureSize("<svg>")).toBeNull();
  });
});
