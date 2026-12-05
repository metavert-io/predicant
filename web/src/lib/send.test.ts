/**
 * Sending through the gateway's relay, and when the app falls back to the RPC:
 * only when the relay is missing (404), unreachable, or declines a transaction
 * (422); never after a refusal (400) or the RPC's rejection through it (502).
 */
import { ComputeBudgetProgram, Connection, Keypair, PublicKey, SystemProgram, Transaction, TransactionInstruction } from "@solana/web3.js";
import { describe, expect, it, vi } from "vitest";
import { gatewayRelay, MISSING_FOR_MS, normalizeStatus, Relay, RelayError } from "./relay";
import { SendProgress, signAndSend } from "./send";

const payer = Keypair.generate();
const BLOCKHASH = Keypair.generate().publicKey.toBase58();
const POLL = { fast: 1, slow: 1 };

function tx(): Transaction {
  const t = new Transaction().add(SystemProgram.transfer({ fromPubkey: payer.publicKey, toPubkey: Keypair.generate().publicKey, lamports: 1000 }));
  t.feePayer = payer.publicKey;
  return t;
}

const signer = {
  publicKey: payer.publicKey,
  async signTransaction(t: Transaction) {
    t.sign(payer);
    return t;
  },
};

function fakeConnection(level: "processed" | "confirmed" | "finalized" = "finalized") {
  const c = {
    getLatestBlockhash: vi.fn(async () => ({ blockhash: BLOCKHASH, lastValidBlockHeight: 100 })),
    sendRawTransaction: vi.fn(async () => "rpc-sig"),
    getSignatureStatuses: vi.fn(async (sigs: string[]) => ({ context: { slot: 1 }, value: sigs.map(() => ({ slot: 1, confirmations: null, err: null, confirmationStatus: level })) })),
  };
  return { c, connection: c as unknown as Connection };
}

/** A fake gateway: answers per path, records what it was asked. */
function fakeGateway(answers: Record<string, (body: unknown) => Response | Promise<Response>>) {
  const calls: Array<{ path: string; body: unknown }> = [];
  const fetchFn = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
    const path = String(url).replace("http://gw", "");
    const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    calls.push({ path, body });
    const a = answers[path];
    if (!a) return json(404, { error: "not found" });
    return a(body);
  }) as unknown as typeof fetch;
  return { calls, fetchFn };
}

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

const relayUp = {
  "/v1/blockhash": () => json(200, { blockhash: BLOCKHASH, last_valid_block_height: 100 }),
  "/v1/tx/send": () => json(200, { signature: "relay-sig" }),
  // Solana's camelCase fields plus confirmation_status, and a top-level slot.
  "/v1/tx/status": (b: unknown) =>
    json(200, { slot: 9, statuses: (b as { signatures: string[] }).signatures.map(() => ({ slot: 8, confirmations: null, err: null, confirmationStatus: "finalized", confirmation_status: "finalized" })) }),
};

async function send(relay: Relay | null, connection: Connection) {
  const progress: SendProgress[] = [];
  const timings = await signAndSend(connection, signer, [tx()], (p) => progress.push(p), { relay, pollMs: POLL });
  return { timings, progress };
}

describe("the gateway relay client", () => {
  it("names each failure", async () => {
    const cases: Array<[Response | Error, string]> = [
      [json(404, { error: "no route" }), "missing"],
      [json(422, { error: "program not forwarded" }), "declined"],
      [json(400, { error: "transaction is not signed" }), "refused"],
      [json(502, { error: "Transaction simulation failed: custom program error: 0x1771" }), "rejected"],
      [new Response("<html>Bad gateway</html>", { status: 502 }), "unreachable"],
      [json(503, {}), "unreachable"],
      [json(429, { error: "slow down" }), "unreachable"],
      [new TypeError("fetch failed"), "unreachable"],
    ];
    for (const [answer, kind] of cases) {
      const relay = gatewayRelay("http://gw", (async () => {
        if (answer instanceof Error) throw answer;
        return answer;
      }) as unknown as typeof fetch);
      const err = await relay.send(new Uint8Array([1, 2, 3])).catch((e) => e);
      expect(err, kind).toBeInstanceOf(RelayError);
      expect((err as RelayError).kind, `${kind}`).toBe(kind);
    }
  });

  it("stops asking for a while after a 404", async () => {
    let t = 1_000;
    const relay = gatewayRelay("http://gw", (async () => json(404, {})) as unknown as typeof fetch, () => t);
    expect(relay.available()).toBe(true);
    await relay.blockhash().catch(() => undefined);
    expect(relay.available()).toBe(false);
    t += MISSING_FOR_MS;
    expect(relay.available()).toBe(true);
  });

  it("sends base64 wire format and reads statuses in either spelling, 32 at a time", async () => {
    const gw = fakeGateway(relayUp);
    const relay = gatewayRelay("http://gw", gw.fetchFn);
    expect(await relay.send(new Uint8Array([1, 2, 3]))).toBe("relay-sig");
    expect(gw.calls[0].body).toEqual({ transaction: "AQID" });
    const sigs = Array.from({ length: 40 }, (_, i) => `s${i}`);
    const st = await relay.statuses(sigs);
    expect(st).toHaveLength(40);
    expect(gw.calls.filter((c) => c.path === "/v1/tx/status").map((c) => (c.body as { signatures: string[] }).signatures.length)).toEqual([32, 8]);
    expect(normalizeStatus({ err: null, confirmation_status: "confirmed" })?.confirmationStatus).toBe("confirmed");
    expect(normalizeStatus({ err: null, confirmationStatus: "processed" })?.confirmationStatus).toBe("processed");
    expect(normalizeStatus(null)).toBeNull();
  });
});

describe("signAndSend through the relay", () => {
  it("uses the relay for the blockhash, the send and the statuses, and still times every stage", async () => {
    const { c, connection } = fakeConnection();
    const gw = fakeGateway(relayUp);
    const { timings, progress } = await send(gatewayRelay("http://gw", gw.fetchFn), connection);
    expect(timings[0].signature).toBe("relay-sig");
    expect(timings[0].processedMs).toBeDefined();
    expect(timings[0].confirmedMs).toBeDefined();
    expect(timings[0].finalizedMs).toBeDefined();
    expect(progress.at(-1)?.phase).toBe("done");
    expect(gw.calls.map((x) => x.path)).toEqual(["/v1/blockhash", "/v1/tx/send", "/v1/tx/status"]);
    expect(c.getLatestBlockhash).not.toHaveBeenCalled();
    expect(c.sendRawTransaction).not.toHaveBeenCalled();
    expect(c.getSignatureStatuses).not.toHaveBeenCalled();
  });

  it("falls back to the RPC for everything when the gateway has no relay (404)", async () => {
    const { c, connection } = fakeConnection();
    const gw = fakeGateway({});
    const { timings } = await send(gatewayRelay("http://gw", gw.fetchFn), connection);
    expect(timings[0].signature).toBe("rpc-sig");
    expect(c.getLatestBlockhash).toHaveBeenCalledTimes(1);
    expect(c.sendRawTransaction).toHaveBeenCalledTimes(1);
    expect(c.getSignatureStatuses).toHaveBeenCalled();
    // After the first 404 it doesn't keep asking.
    expect(gw.calls.map((x) => x.path)).toEqual(["/v1/blockhash"]);
  });

  it("falls back to the RPC when the relay is unreachable", async () => {
    const { c, connection } = fakeConnection();
    const relay = gatewayRelay("http://gw", (async () => {
      throw new TypeError("fetch failed");
    }) as unknown as typeof fetch);
    const { timings } = await send(relay, connection);
    expect(timings[0].signature).toBe("rpc-sig");
    expect(c.sendRawTransaction).toHaveBeenCalledTimes(1);
  });

  it("sends a transaction the relay declines (422) straight to the RPC, and keeps polling through the relay", async () => {
    const { c, connection } = fakeConnection();
    const gw = fakeGateway({ ...relayUp, "/v1/tx/send": () => json(422, { error: "program not forwarded" }) });
    const { timings } = await send(gatewayRelay("http://gw", gw.fetchFn), connection);
    expect(timings[0].signature).toBe("rpc-sig");
    expect(c.sendRawTransaction).toHaveBeenCalledTimes(1);
    expect(c.getLatestBlockhash).not.toHaveBeenCalled();
    expect(c.getSignatureStatuses).not.toHaveBeenCalled();
  });

  it("shows a refusal (400) and never sends it elsewhere", async () => {
    const { c, connection } = fakeConnection();
    const gw = fakeGateway({ ...relayUp, "/v1/tx/send": () => json(400, { error: "transaction is too large" }) });
    const progress: SendProgress[] = [];
    await expect(signAndSend(connection, signer, [tx()], (p) => progress.push(p), { relay: gatewayRelay("http://gw", gw.fetchFn), pollMs: POLL })).rejects.toThrow(
      "The gateway wouldn't send it: transaction is too large.",
    );
    expect(progress.at(-1)).toMatchObject({ phase: "error", error: "The gateway wouldn't send it: transaction is too large." });
    expect(c.sendRawTransaction).not.toHaveBeenCalled();
  });

  it("shows the RPC's rejection through the relay (502) in plain words, without a second try", async () => {
    const { c, connection } = fakeConnection();
    const gw = fakeGateway({ ...relayUp, "/v1/tx/send": () => json(502, { error: "Transaction simulation failed: Attempt to debit an account but found no record of a prior credit." }) });
    const err = await send(gatewayRelay("http://gw", gw.fetchFn), connection).catch((e: Error) => e);
    expect(err).toBeInstanceOf(Error);
    expect((err as Error).message).toMatch(/^Transaction simulation failed/);
    expect(c.sendRawTransaction).not.toHaveBeenCalled();
  });

  it("goes straight to the RPC without a relay", async () => {
    const { c, connection } = fakeConnection();
    const { timings } = await send(null, connection);
    expect(timings[0].signature).toBe("rpc-sig");
    expect(c.getLatestBlockhash).toHaveBeenCalledTimes(1);
  });
});

describe("before the wallet sees it", () => {
  const sim = (value: Record<string, unknown>) => vi.fn(async () => ({ context: { slot: 1 }, value }));
  const ok = { err: null, unitsConsumed: 50_000, loadedAccountsDataSize: 1_000_000 };

  it("adds generous compute-unit and loaded-data limits from simulation, with room for a wallet's own instructions", async () => {
    const t = tx();
    t.recentBlockhash = BLOCKHASH;
    const { prepareForWallet } = await import("./send");
    const connection = { simulateTransaction: sim(ok) } as unknown as Connection;
    expect(await prepareForWallet(connection, t)).toBe(true);
    const [units] = t.instructions;
    expect(units.programId.equals(ComputeBudgetProgram.programId) && units.data[0]).toBe(2);
    // 50,000 x 1.5 + 50,000: room for instructions a wallet adds before signing.
    expect(units.data.readUInt32LE(1)).toBe(125_000);
    // A data limit of exactly the measured size broke sends once Phantom added its own instructions: 8 MB of room.
    const data = t.instructions.find((ix) => ix.programId.equals(ComputeBudgetProgram.programId) && ix.data[0] === 4);
    expect(data?.data.readUInt32LE(1)).toBe(1_000_000 + 8 * 1024 * 1024);
    expect(t.instructions).toHaveLength(3);
  });

  it("adds nothing to a transaction with its own compute budget, and leaves one that does not simulate as it is", async () => {
    const { prepareForWallet } = await import("./send");
    const own = tx().add(ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }));
    own.recentBlockhash = BLOCKHASH;
    expect(await prepareForWallet({ simulateTransaction: sim(ok) } as unknown as Connection, own)).toBe(true);
    expect(own.instructions).toHaveLength(2);
    const failing = tx();
    failing.recentBlockhash = BLOCKHASH;
    expect(await prepareForWallet({ simulateTransaction: sim({ err: { InstructionError: [0, "Custom"] } }) } as unknown as Connection, failing)).toBe(false);
    expect(failing.instructions).toHaveLength(1);
    const broken = { simulateTransaction: vi.fn(async () => Promise.reject(new Error("429"))) } as unknown as Connection;
    expect(await prepareForWallet(broken, failing)).toBe(false);
  });

  it("stops before the wallet opens when the first transaction's simulation fails, with the program's error", async () => {
    const { c } = fakeConnection();
    // create_market refusing a 60 s reading window: BadRule (6006), as the RPC reports it.
    const logs = ["Program log: AnchorError occurred. Error Code: BadRule. Error Number: 6006. Error Message: The market rule is not valid."];
    const conn = { ...c, simulateTransaction: sim({ err: { InstructionError: [1, { Custom: 6006 }] }, logs }) } as unknown as Connection;
    const sign = vi.fn(async (t: Transaction) => (t.sign(payer), t));
    const progress: SendProgress[] = [];
    const err = await signAndSend(conn, { publicKey: payer.publicKey, signTransaction: sign }, [tx()], (p) => progress.push(p), { relay: null, pollMs: POLL }).catch((e: Error) => e);
    expect((err as Error).message).toBe("The market rule is not valid.");
    expect(progress.at(-1)).toMatchObject({ phase: "error", error: "The market rule is not valid." });
    expect(sign).not.toHaveBeenCalled();
    expect(c.sendRawTransaction).not.toHaveBeenCalled();
    // Without logs, the error number names it from the IDL.
    const bare = { ...c, simulateTransaction: sim({ err: { InstructionError: [1, { Custom: 6006 }] }, logs: [] }) } as unknown as Connection;
    const named = await signAndSend(bare, { publicKey: payer.publicKey, signTransaction: sign }, [tx()], () => {}, { relay: null, pollMs: POLL }).catch((e: Error) => e);
    expect((named as Error).message).toBe("Rule parameters are invalid.");
    expect(sign).not.toHaveBeenCalled();
  });

  it("goes on to the wallet when the RPC can't simulate at all", async () => {
    const { c } = fakeConnection();
    const conn = { ...c, simulateTransaction: vi.fn(async () => Promise.reject(new Error("429 Too Many Requests"))) } as unknown as Connection;
    const sign = vi.fn(async (t: Transaction) => (t.sign(payer), t));
    await signAndSend(conn, { publicKey: payer.publicKey, signTransaction: sign }, [tx()], () => {}, { relay: null, pollMs: POLL });
    expect(sign).toHaveBeenCalledTimes(1);
  });

  it("lowers a built-in compute limit to what simulation measured, never raises it, and leaves passkey transactions alone", async () => {
    const { prepareForWallet } = await import("./send");
    const limitOf = (t: Transaction) => t.instructions.find((ix) => ix.programId.equals(ComputeBudgetProgram.programId) && ix.data[0] === 2)!.data.readUInt32LE(1);
    // An order as the gateway built it: compute_limit(1_000_000) first. ~60,000 measured → 140,000.
    const order = new Transaction().add(ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 }), ...tx().instructions);
    order.feePayer = payer.publicKey;
    order.recentBlockhash = BLOCKHASH;
    expect(await prepareForWallet({ simulateTransaction: sim({ err: null, unitsConsumed: 60_000 }) } as unknown as Connection, order)).toBe(true);
    expect(limitOf(order)).toBe(140_000);
    expect(order.instructions).toHaveLength(2);
    // Never raised: 400,000 stays when the simulation measured more room than that.
    const small = new Transaction().add(ComputeBudgetProgram.setComputeUnitLimit({ units: 100_000 }), ...tx().instructions);
    small.feePayer = payer.publicKey;
    small.recentBlockhash = BLOCKHASH;
    await prepareForWallet({ simulateTransaction: sim({ err: null, unitsConsumed: 90_000 }) } as unknown as Connection, small);
    expect(limitOf(small)).toBe(100_000);
    // A passkey (Secp256r1) transaction keeps the limit it was built with.
    const passkey = new Transaction().add(
      ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 }),
      new TransactionInstruction({ programId: new PublicKey("Secp256r1SigVerify1111111111111111111111111"), keys: [], data: Buffer.alloc(16) }),
      ...tx().instructions,
    );
    passkey.feePayer = payer.publicKey;
    passkey.recentBlockhash = BLOCKHASH;
    await prepareForWallet({ simulateTransaction: sim({ err: null, unitsConsumed: 60_000 }) } as unknown as Connection, passkey);
    expect(limitOf(passkey)).toBe(1_000_000);
  });

  it("signs together when each simulates alone, one at a time when a later one needs an earlier one", async () => {
    const run = async (secondSimulates: boolean) => {
      const { c } = fakeConnection();
      let n = 0;
      const conn = { ...c, simulateTransaction: vi.fn(async () => ({ context: { slot: 1 }, value: n++ === 1 && !secondSimulates ? { err: "AccountNotFound" } : ok })) } as unknown as Connection;
      const all = vi.fn(async (ts: Transaction[]) => ts.map((t) => (t.sign(payer), t)));
      const one = vi.fn(async (t: Transaction) => (t.sign(payer), t));
      await signAndSend(conn, { publicKey: payer.publicKey, signTransaction: one, signAllTransactions: all }, [tx(), tx()], () => {}, { relay: null, pollMs: POLL });
      return { all: all.mock.calls.length, one: one.mock.calls.length };
    };
    expect(await run(true)).toEqual({ all: 1, one: 0 });
    expect(await run(false)).toEqual({ all: 0, one: 2 });
  });
});

describe("a transaction that doesn't land at once", () => {
  const landed = (level: "processed" | "confirmed" | "finalized") => ({ slot: 8, confirmations: null, err: null, confirmationStatus: level });

  it("polls more slowly as it waits, re-sends the same transaction, and gives up when its blockhash expires", async () => {
    // A badge mint once polled /v1/tx/status 699 times in 90 s (every 120 ms) and was never sent again.
    vi.useFakeTimers({ toFake: ["setTimeout", "performance"] });
    try {
      const { trackSignature, NOT_LANDED } = await import("./send");
      const statuses = vi.fn(async (sigs: string[]) => sigs.map(() => null));
      // The blockhash lasts about 70 s; every re-send before then goes out.
      const resend = vi.fn(async () => (performance.now() < 70_000 ? ("sent" as const) : ("expired" as const)));
      const t = { signature: "sig", sentAt: performance.now() } as { signature: string; sentAt: number; error?: string };
      const done = trackSignature(statuses, t, () => {}, { untilFinalized: true, resend });
      await vi.advanceTimersByTimeAsync(95_000);
      await done;
      expect(t.error).toBe(NOT_LANDED);
      // 400 ms rising to 2 s: about 40 polls up to the expiry, not 600.
      expect(statuses.mock.calls.length).toBeLessThanOrEqual(45);
      expect(statuses.mock.calls.length).toBeGreaterThan(30);
      // Every 2.5 s until the blockhash expired (about 28), then stopped.
      expect(resend.mock.calls.length).toBeGreaterThanOrEqual(25);
      expect(resend.mock.calls.length).toBeLessThanOrEqual(30);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a confirmed transaction costs a handful of polls and no re-sends", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "performance"] });
    try {
      const { trackSignature } = await import("./send");
      const start = performance.now();
      // Processed at once, confirmed after ~1.5 s, finalized after ~14 s.
      const statuses = vi.fn(async (sigs: string[]) => {
        const at = performance.now() - start;
        return sigs.map(() => landed(at >= 14_000 ? "finalized" : at >= 1_500 ? "confirmed" : "processed"));
      });
      const resend = vi.fn(async () => "sent" as const);
      const t = { signature: "sig", sentAt: start } as { signature: string; sentAt: number; confirmedMs?: number; finalizedMs?: number };
      const done = trackSignature(statuses, t, () => {}, { untilFinalized: true, resend });
      await vi.advanceTimersByTimeAsync(30_000);
      await done;
      expect(t.confirmedMs).toBeDefined();
      expect(t.finalizedMs).toBeDefined();
      // Before: polls every 120 ms to confirmed and 400 ms to finalized (about 45).
      expect(statuses.mock.calls.length).toBeLessThanOrEqual(12);
      expect(resend).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("re-sends the same signed transaction through the relay until it's confirmed", async () => {
    const { connection } = fakeConnection();
    let polls = 0;
    const gw = fakeGateway({
      ...relayUp,
      "/v1/tx/status": (b: unknown) => json(200, { statuses: (b as { signatures: string[] }).signatures.map(() => (++polls < 6 ? null : landed("finalized"))) }),
    });
    const timings = await signAndSend(connection, signer, [tx()], () => {}, { relay: gatewayRelay("http://gw", gw.fetchFn), pollMs: { fast: 2, slow: 2 }, resendMs: 1 });
    expect(timings[0].finalizedMs).toBeDefined();
    const sends = gw.calls.filter((x) => x.path === "/v1/tx/send").map((x) => (x.body as { transaction: string }).transaction);
    expect(sends.length).toBeGreaterThan(1);
    expect(new Set(sends).size).toBe(1);
  });

  it("says plainly that nothing was charged when the blockhash expires before it lands", async () => {
    const { c, connection } = fakeConnection();
    let sent = 0;
    const gw = fakeGateway({
      ...relayUp,
      "/v1/tx/send": () => (sent++ === 0 ? json(200, { signature: "relay-sig" }) : json(502, { error: "Transaction simulation failed: Blockhash not found" })),
      "/v1/tx/status": (b: unknown) => json(200, { statuses: (b as { signatures: string[] }).signatures.map(() => null) }),
    });
    const progress: SendProgress[] = [];
    const err = await signAndSend(connection, signer, [tx()], (p) => progress.push(p), { relay: gatewayRelay("http://gw", gw.fetchFn), pollMs: { fast: 1, slow: 1 }, resendMs: 1 }).catch((e: Error) => e);
    expect((err as Error).message).toMatch(/didn't land.*nothing was charged/);
    expect(progress.at(-1)?.phase).toBe("error");
    expect(c.sendRawTransaction).not.toHaveBeenCalled();
  });
});
