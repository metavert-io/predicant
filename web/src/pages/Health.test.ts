// @vitest-environment happy-dom
// The Health page in demo mode: the summary, every section behind its tab, and the tab in the
// address. Then each section with an older gateway's answer and with nothing at all: the page
// must say what's missing, never break.
import { act, createElement, ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { OLDER_GATEWAY } from "../test/health-fixtures";
import { button, click, closePage, main, openPage, waitFor } from "../test/app";

const tab = (name: string) => [...main().querySelectorAll<HTMLButtonElement>("[role='tab']")].find((b) => b.textContent?.startsWith(name));
const panel = () => main().querySelector("[role='tabpanel']")!.textContent ?? "";

describe("the Health page in demo mode", () => {
  beforeAll(() => openPage("/health", (t) => t.includes("Something is failing")));
  afterAll(closePage);

  it("sums up first: what's failing, most severe first, with links, the commit and the RPC budget", () => {
    const items = [...main().querySelectorAll("ul[aria-label='What needs attention'] > li")].map((li) => li.textContent ?? "");
    expect(items).toHaveLength(3);
    expect(items[0]).toMatch(/^Critical/);
    expect(items[1]).toMatch(/^Warning/);
    expect(main().querySelector("ul[aria-label='What needs attention'] a[href*='/m/']")).not.toBeNull();
    expect(main().textContent).toContain("5db8d0c");
    expect(main().textContent).toMatch(/21% ?of Helius Developer/);
  });

  it("shows every section behind its tab, with something in each", async () => {
    const expected: Array<[string, RegExp]> = [
      ["Markets", /Deadlines[\s\S]*Missing price readings[\s\S]*Money checks/],
      ["Bots", /Processes[\s\S]*Keeper[\s\S]*Market maker[\s\S]*Agent swarm[\s\S]*degen-moon/],
      ["Witnesses", /Readings signed[\s\S]*Witness keys[\s\S]*api\.weather\.gov[\s\S]*Disagreements/],
      ["Chain and feed", /Index[\s\S]*Transaction feed[\s\S]*Live[\s\S]*This gateway/],
      ["RPC budget", /Use against the plan[\s\S]*Credits per 10 minutes[\s\S]*History/],
      ["Wallets", /Operator wallets[\s\S]*2\.5 days left/],
      ["Faucet", /Faucet[\s\S]*pUSDC handed out[\s\S]*Faucet wallet[\s\S]*Refused claims[\s\S]*Claims[\s\S]*Ours/],
      ["Events", /Event log[\s\S]*Failed sends in browsers/],
    ];
    for (const [name, re] of expected) {
      await click(tab(name));
      expect(tab(name)!.getAttribute("aria-selected")).toBe("true");
      await waitFor(() => re.test(panel())).catch(() => {
        throw new Error(`${name}: ${panel().slice(0, 400)}`);
      });
    }
    await waitFor(() => panel().includes("Reading 2 of the SOL market"));
  });

  it("keeps the tab in the address and badges tabs that have issues", async () => {
    await click(tab("Wallets"));
    expect(window.location.hash).toContain("tab=wallets");
    expect(tab("Wallets")!.textContent).toMatch(/1 issue/);
    expect(tab("Markets")!.textContent).toMatch(/2 issues/);
    expect(tab("Witnesses")!.textContent).not.toMatch(/issue/);
  });

  it("a summary line leads to its section", async () => {
    await click(tab("Markets"));
    await click(button(/See Wallets/));
    expect(tab("Wallets")!.getAttribute("aria-selected")).toBe("true");
  });

  it("lists faucet claims and filters them by whose wallets they were", async () => {
    await click(tab("Faucet"));
    const rows = () => [...main().querySelectorAll("[role='tabpanel'] tbody tr")].map((tr) => tr.textContent ?? "");
    await waitFor(() => rows().length > 0);
    expect(rows().some((r) => r.includes("Ours")) && rows().some((r) => !r.includes("Ours"))).toBe(true);
    expect(main().querySelector("[role='tabpanel'] tbody a[href*='/tx/']")).not.toBeNull();
    await click(button("Outside users", main()));
    await waitFor(() => rows().length > 0 && rows().every((r) => !r.includes("Ours")));
    await click(button("Ours", main()));
    await waitFor(() => rows().length > 0 && rows().every((r) => r.includes("Ours")));
    // The totals stay those of every wallet.
    await click(button("7 days", main()));
    expect(panel()).toMatch(/to our own wallets/);
    expect(panel()).toMatch(/Wallet claimed within the hour/);
  });

  it("filters events by level", async () => {
    await click(tab("Events"));
    await waitFor(() => panel().includes("Settled the market"));
    await click(button("Errors", main()));
    await waitFor(() => !panel().includes("Settled the market") && panel().includes("degen-moon failed"));
  });
});

describe("each section with an older gateway, or nothing at all", () => {
  async function render(node: ReactNode): Promise<string> {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const router = createMemoryRouter([{ path: "/", element: node }]);
    await act(async () => root.render(createElement(RouterProvider, { router })));
    await act(async () => new Promise((r) => setTimeout(r, 10)));
    const t = host.textContent ?? "";
    await act(async () => root.unmount());
    host.remove();
    return t;
  }
  const missing = async () => Promise.reject(new Error("The gateway doesn't answer this yet."));

  for (const [name, raw] of [
    ["an older gateway", OLDER_GATEWAY],
    ["an empty answer", {}],
  ] as const) {
    it(`renders every section from ${name}`, async () => {
      // Imported here, after the demo above loaded the app with its settings.
      const { normalize } = await import("../lib/health");
      const { MarketsSection } = await import("../components/health/Markets");
      const { BotsSection } = await import("../components/health/Bots");
      const { WitnessesSection } = await import("../components/health/Witnesses");
      const { ChainSection } = await import("../components/health/Chain");
      const { RpcSection } = await import("../components/health/Rpc");
      const { WalletsSection } = await import("../components/health/Wallets");
      const { EventsSection } = await import("../components/health/Events");
      const { FaucetSection } = await import("../components/health/Faucet");
      const h = normalize(raw);
      const texts: string[] = [];
      for (const node of [
        createElement(MarketsSection, { h }),
        createElement(BotsSection, { h }),
        createElement(WitnessesSection, { h }),
        createElement(ChainSection, { h }),
        createElement(RpcSection, { h, loadHistory: missing }),
        createElement(WalletsSection, { h }),
        createElement(EventsSection, { h, loadEvents: missing }),
        createElement(FaucetSection, { h, loadLog: missing }),
        createElement(FaucetSection, { h, loadLog: async () => raw }),
      ])
        texts.push(await render(node));
      expect(texts.every((t) => t.length > 0)).toBe(true);
      expect(texts[0]).toMatch(/doesn't run money checks yet/);
      expect(texts[2]).toMatch(/No hosted witness reports|doesn't report its activity/);
      expect(texts[3]).toMatch(/doesn't report its feed yet/);
      expect(texts[4]).toMatch(/doesn't keep hourly history yet/);
      expect(texts[6]).toMatch(/doesn't keep an event log yet/);
      expect(texts[6]).toMatch(/doesn't collect browser reports yet/);
      expect(texts[7]).toMatch(/doesn't keep a faucet log yet/);
      expect(texts[8]).toMatch(/No faucet claims in the last 30 days\./);
      expect(texts[1]).not.toMatch(/Price-market seeder/);
    });
  }

  it("shows the price-market seeder only when one reports, with what it made and left out", async () => {
    const { normalize } = await import("../lib/health");
    const { BotsSection } = await import("../components/health/Bots");
    const now = OLDER_GATEWAY.now;
    const seeder = {
      name: "seeder",
      pubkey: "FFAR7S8WVe4zYyMMVKutpecTcqVZ1FN1PqEErwdRh1X",
      started_ts: now - 7_200,
      updated_ts: now - 30,
      reporting: true,
      last_ok_ts: now - 600,
      last_error_ts: null,
      last_error: null,
      ops: {
        v: 1,
        hours: [{ hour: now - 600, sent: { create_market: 6, withdraw: 2 }, failed: { create_market: 1 }, skipped: { exists: 4, daily_limit: 3, low_sol: 1 } }],
        last_ok: { create_market: now - 600, withdraw: now - 590 },
        failures: {},
        stuck: [],
      },
    };
    const t = await render(createElement(BotsSection, { h: normalize({ ...OLDER_GATEWAY, processes: [...OLDER_GATEWAY.processes, seeder] }) }));
    expect(t).toMatch(/Price-market seeder/);
    expect(t).toMatch(/Create markets/);
    expect(t).toMatch(/Withdraw/);
    expect(t).toMatch(/Already there[\s\S]*Daily limit reached|Daily limit reached[\s\S]*Already there/);
    expect(t).toMatch(/At its SOL floor/);
  });
});
