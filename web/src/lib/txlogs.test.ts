import { describe, expect, it, vi } from "vitest";
import { transactionLogs } from "./chain";

describe("transaction logs for history", () => {
  it("asks for version 1 transactions and keeps order, null where the RPC has none", async () => {
    let sent: Array<{ id: number; params: [string, { maxSupportedTransactionVersion: number }] }> = [];
    const fetchFn = vi.fn(async (_url: string | URL | Request, init?: RequestInit) => {
      sent = JSON.parse(String(init?.body));
      // Answers out of order; the second signature errors (as one past the version limit used to).
      return new Response(
        JSON.stringify([
          { jsonrpc: "2.0", id: 2, result: { slot: 30, blockTime: 300, meta: { logMessages: ["c"] } } },
          { jsonrpc: "2.0", id: 1, error: { code: -32015, message: "Transaction version (2) is not supported" } },
          { jsonrpc: "2.0", id: 0, result: { slot: 10, blockTime: null, meta: { logMessages: ["a"] } } },
        ]),
        { status: 200 },
      );
    }) as unknown as typeof fetch;
    const out = await transactionLogs("http://rpc", ["s0", "s1", "s2"], fetchFn);
    expect(sent.map((r) => r.params[1].maxSupportedTransactionVersion)).toEqual([1, 1, 1]);
    expect(out.map((t) => t?.slot ?? null)).toEqual([10, null, 30]);
    expect(out[0]?.meta?.logMessages).toEqual(["a"]);
    expect(await transactionLogs("http://rpc", [], fetchFn)).toEqual([]);
  });
});
