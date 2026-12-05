/**
 * Browser error reports: what leaves the browser (nothing personal), when (only
 * with a gateway as the source, throttled), and that a failing report never
 * touches the send it is about.
 */
import { Connection, Keypair, SystemProgram, Transaction } from "@solana/web3.js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { signAndSend } from "./send";
import { browserFamily, programErrorName, reportClientError, resetTelemetryForTests, scrubError, setTelemetryGateway, telemetryAction } from "./telemetry";

const WALLET = "9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy";

function recorder() {
  const calls: Array<{ url: string; body: Record<string, unknown>; init: RequestInit }> = [];
  const fetchFn = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
    calls.push({ url: String(url), body: JSON.parse(String(init?.body)), init: init ?? {} });
    return new Response('{"ok":true}', { status: 202 });
  }) as unknown as typeof fetch;
  return { calls, fetchFn };
}

/** Reports leave on a later tick. */
const tick = () => new Promise((r) => setTimeout(r, 5));

afterEach(() => resetTelemetryForTests());

describe("browser error reports", () => {
  it("send nothing without a gateway as the data source", async () => {
    const { calls, fetchFn } = recorder();
    resetTelemetryForTests({ fetch: fetchFn });
    reportClientError({ action: "order", phase: "send", error: new Error("boom") });
    await tick();
    expect(calls).toHaveLength(0);
  });

  it("carry the action, phase, error name, version and browser family, and no address", async () => {
    const { calls, fetchFn } = recorder();
    resetTelemetryForTests({ fetch: fetchFn });
    setTelemetryGateway("https://gw.example/");
    reportClientError({
      action: "order",
      phase: "simulate",
      error: `Simulation failed for ${WALLET}: {"InstructionError":[0,{"Custom":6001}]}`,
      logs: [`Program log: signer ${WALLET}`, "Program log: AnchorError occurred. Error Code: BadCloseTime. Error Number: 6001."],
    });
    expect(calls).toHaveLength(0); // never sent in the same tick
    await tick();
    expect(calls).toHaveLength(1);
    const { url, body, init } = calls[0];
    expect(url).toBe("https://gw.example/v1/telemetry/client");
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("omit");
    expect(Object.keys(body).sort()).toEqual(["action", "app_version", "browser", "error", "error_name", "phase"]);
    expect(body).toMatchObject({ action: "order", phase: "simulate", error_name: "BadCloseTime" });
    expect(JSON.stringify(body)).not.toContain(WALLET);
    expect(String(body.error)).toContain("<key>");
    expect(String(init.body).length).toBeLessThan(2048);
  });

  it("skip the person declining in their wallet", async () => {
    const { calls, fetchFn } = recorder();
    resetTelemetryForTests({ fetch: fetchFn });
    setTelemetryGateway("https://gw.example");
    reportClientError({ action: "order", phase: "sign", error: new Error("User rejected the request.") });
    await tick();
    expect(calls).toHaveLength(0);
  });

  it("are throttled: the same failure once in five minutes, five a minute", async () => {
    const { calls, fetchFn } = recorder();
    let t = 1_000_000;
    resetTelemetryForTests({ fetch: fetchFn, now: () => t });
    setTelemetryGateway("https://gw.example");
    for (let i = 0; i < 3; i++) reportClientError({ action: "claim", phase: "send", error: new Error("Blockhash not found") });
    await tick();
    expect(calls).toHaveLength(1);
    for (let i = 0; i < 10; i++) reportClientError({ action: "order", phase: "send", error: new Error(`failure kind ${"abcdefghij"[i]}`) });
    await tick();
    expect(calls).toHaveLength(5);
    t += 61_000;
    reportClientError({ action: "order", phase: "send", error: new Error("another failure") });
    reportClientError({ action: "claim", phase: "send", error: new Error("Blockhash not found") }); // still within five minutes
    await tick();
    expect(calls).toHaveLength(6);
  });

  it("never throw, even when fetch does", async () => {
    resetTelemetryForTests({
      fetch: (() => {
        throw new Error("no network");
      }) as unknown as typeof fetch,
    });
    setTelemetryGateway("https://gw.example");
    expect(() => reportClientError({ action: "order", phase: "send", error: { weird: true } })).not.toThrow();
    await tick();
  });

  it("name the browser coarsely and the program's errors", () => {
    expect(browserFamily("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")).toBe("chrome");
    expect(browserFamily("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36", true)).toBe("brave");
    expect(browserFamily("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0")).toBe("edge");
    expect(browserFamily("Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0")).toBe("firefox");
    expect(browserFamily("Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1")).toBe("mobile-safari");
    expect(browserFamily("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15")).toBe("safari");
    expect(browserFamily("Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36")).toBe("mobile-chrome");
    expect(browserFamily("curl/8.0")).toBe("other");
    expect(programErrorName("custom program error: 0x1771")).toBe("BadCloseTime");
    expect(programErrorName('{"InstructionError":[0,{"Custom":6001}]}')).toBe("BadCloseTime");
    expect(programErrorName("insufficient funds")).toBeUndefined();
    expect(scrubError(`Wallet ${WALLET} can't pay 12345678 lamports, see https://x.io/a?b=c or mail me@x.io`)).toBe("Wallet <key> can't pay <n> lamports, see <url> or mail <email>");
    expect(scrubError("word ".repeat(100)).length).toBeLessThanOrEqual(200);
    expect(telemetryAction("redeem_many")).toBe("redeem");
    expect(telemetryAction("create")).toBe("create_market");
    expect(telemetryAction("open_price")).toBe("open_market");
    expect(telemetryAction("something_new")).toBe("other");
  });
});

describe("signAndSend's reports", () => {
  const payer = Keypair.generate();
  const signer = {
    publicKey: payer.publicKey,
    async signTransaction(t: Transaction) {
      t.sign(payer);
      return t;
    },
  };
  const tx = () => {
    const t = new Transaction().add(SystemProgram.transfer({ fromPubkey: payer.publicKey, toPubkey: Keypair.generate().publicKey, lamports: 1000 }));
    t.feePayer = payer.publicKey;
    return t;
  };

  it("report a failed simulation (and stop before the wallet), and a failed send with its own error unchanged", async () => {
    const { calls, fetchFn } = recorder();
    resetTelemetryForTests({ fetch: fetchFn });
    setTelemetryGateway("https://gw.example");
    const base = {
      getLatestBlockhash: async () => ({ blockhash: Keypair.generate().publicKey.toBase58(), lastValidBlockHeight: 100 }),
      getSignatureStatuses: async () => ({ context: { slot: 1 }, value: [null] }),
    };
    const failing = {
      ...base,
      simulateTransaction: async () => ({ context: { slot: 1 }, value: { err: { InstructionError: [0, { Custom: 6001 }] }, logs: ["Program log: Error Code: BadCloseTime."] } }),
      sendRawTransaction: async () => "never",
    } as unknown as Connection;
    await expect(signAndSend(failing, signer, [tx()], () => undefined, { relay: null, telemetry: "settle" })).rejects.toThrow(/Close time/);
    const unsent = {
      ...base,
      simulateTransaction: async () => ({ context: { slot: 1 }, value: { err: null, logs: [] } }),
      sendRawTransaction: async () => {
        throw new Error("Transaction simulation failed: Blockhash not found");
      },
    } as unknown as Connection;
    await expect(signAndSend(unsent, signer, [tx()], () => undefined, { relay: null, telemetry: "settle" })).rejects.toThrow(/network moved on/);
    await tick();
    expect(calls.map((c) => [c.body.action, c.body.phase, c.body.error_name])).toEqual([
      ["settle", "simulate", "BadCloseTime"],
      ["settle", "send", undefined],
    ]);
    expect(JSON.stringify(calls)).not.toContain(payer.publicKey.toBase58());
  });

  it("say the same thing when the report itself fails", async () => {
    resetTelemetryForTests({ fetch: (async () => Promise.reject(new Error("offline"))) as unknown as typeof fetch });
    setTelemetryGateway("https://gw.example");
    const connection = {
      getLatestBlockhash: async () => ({ blockhash: Keypair.generate().publicKey.toBase58(), lastValidBlockHeight: 100 }),
      simulateTransaction: async () => ({ context: { slot: 1 }, value: { err: "AccountNotFound", logs: [] } }),
      sendRawTransaction: async () => "sig",
      getSignatureStatuses: async () => ({ context: { slot: 1 }, value: [{ slot: 1, confirmations: null, err: null, confirmationStatus: "finalized" }] }),
    } as unknown as Connection;
    await expect(signAndSend(connection, signer, [tx()], () => undefined, { relay: null, pollMs: { fast: 1, slow: 1 } })).rejects.toThrow("Your wallet has no devnet SOL for fees yet.");
    await tick();
  });
});
