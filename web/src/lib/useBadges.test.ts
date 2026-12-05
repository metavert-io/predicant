// @vitest-environment happy-dom
// A badge earned a moment ago showed on Rewards only at the provider's next
// minute poll. Opening Rewards (and clicking the header's gift) reads again.
import { act, createElement, Fragment, ReactNode } from "react";
import { createRoot, Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const reads = vi.fn(async (_c: unknown, owner: string) => ({ owner, badges: [], claimable: 0, chainOnly: true }));
vi.mock("./badges", async (orig) => ({ ...(await orig<typeof import("./badges")>()), readBadgesFromChain: (c: unknown, o: string) => reads(c, o) }));
// Stable, like the real provider's memoized values.
const data = { chain: { connection: {} }, kind: "chain", gateway: "none" };
const actor = { address: "Vote111111111111111111111111111111111111111", signer: null };
vi.mock("./data", () => ({ useData: () => data }));
vi.mock("./wallet", () => ({ useActor: () => actor }));

const { BadgesProvider, useBadges, useFreshBadges } = await import("./useBadges");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let api: ReturnType<typeof useBadges> | null = null;

function Header() {
  api = useBadges();
  return null;
}
function RewardsLike() {
  useFreshBadges();
  return null;
}
const render = async (children: ReactNode) => {
  await act(async () => root.render(createElement(BadgesProvider, null, createElement(Fragment, null, children))));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
};

beforeEach(() => {
  reads.mockClear();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
});

describe("badges are read again when someone looks at them", () => {
  it("reads once when the app starts, again when Rewards opens", async () => {
    await render(createElement(Header));
    expect(reads).toHaveBeenCalledTimes(1);
    vi.useFakeTimers({ toFake: ["Date"], now: Date.now() + 5_000 });
    await render([createElement(Header, { key: "h" }), createElement(RewardsLike, { key: "r" })]);
    expect(reads).toHaveBeenCalledTimes(2);
  });

  it("reads again when the gift is clicked, at most once a second", async () => {
    await render(createElement(Header));
    expect(reads).toHaveBeenCalledTimes(1);
    vi.useFakeTimers({ toFake: ["Date"], now: Date.now() + 5_000 });
    await act(async () => api!.refresh());
    await act(async () => api!.refresh());
    expect(reads).toHaveBeenCalledTimes(2);
  });
});
