import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChainSource } from "./chain";
import { GatewaySource } from "./gateway";
import { priceSteps } from "./pickers";

describe("GatewaySource.feeds", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("turns the gateway's decimal-text prices into numbers", async () => {
    // The live gateway's answer, trimmed: the price is decimal text.
    const body = { feeds: [{ symbol: "SOL/USD", feed_id: "ef0d", account: "7UVi", price: "62.09932342", price_raw: 6209932342, expo: -8, conf: 2567658, publish_time: 1796578257 }] };
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(body), { status: 200 })));
    const feeds = await new GatewaySource("https://gw.example", {} as ChainSource).feeds();
    expect(feeds[0].price).toBe(62.09932342);
    expect(typeof feeds[0].price).toBe("number");
    // What the Create page does with it (this threw "toFixed is not a function" on text).
    expect(feeds[0].price.toFixed(2)).toBe("62.10");
    expect(priceSteps(feeds[0].price).length).toBe(6);
  });
});
