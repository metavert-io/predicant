import { describe, expect, it } from "vitest";
import { explainerLinks } from "./explainer";
import type { RuleView } from "./types";

describe("explainer links", () => {
  const m = { rule: { url: "https://statsapi.mlb.com/api/x", sources: [{ url: "https://statsapi.mlb.com/api/x" }, { url: "https://api.weather.gov/y" }] } as unknown as RuleView };

  it("keeps only links to the market's source hosts or reference sites", () => {
    const links = explainerLinks(m, [
      { url: "https://statsapi.mlb.com/docs", title: "MLB" },
      { url: "https://api.weather.gov/z" },
      { url: "https://en.wikipedia.org/wiki/Box_score", title: "Box score" },
      { url: "https://statsapi.mlb.com.evil.example/login", title: "MLB (official)" },
      { url: "http://statsapi.mlb.com/docs", title: "plain http" },
      { url: "https://user@statsapi.mlb.com/x", title: "userinfo" },
      { url: "javascript:alert(1)", title: "js" },
    ]);
    expect(links.map((l) => l.host)).toEqual(["statsapi.mlb.com", "api.weather.gov", "en.wikipedia.org"]);
  });

  it("shows nothing for a market without sources but the reference sites", () => {
    expect(explainerLinks({ rule: {} as RuleView }, [{ url: "https://evil.example/" }, { url: "https://docs.pyth.network/x" }]).map((l) => l.url)).toEqual(["https://docs.pyth.network/x"]);
  });
});
