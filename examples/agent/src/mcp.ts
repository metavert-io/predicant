/**
 * A minimal MCP client for Predicant's gateway (streamable HTTP, JSON responses).
 * Any MCP client works; this one is ~50 lines so you can see every request.
 */

export interface Mcp {
  /** Names of the tools the server offers (tools/list). */
  tools(): Promise<string[]>;
  /** Call a tool and return its structured result (the REST-shaped JSON). */
  call<T = any>(tool: string, args?: Record<string, unknown>): Promise<T>;
}

export class HttpMcp implements Mcp {
  private id = 0;
  private ready: Promise<void> | null = null;

  constructor(private url: string, private timeoutMs = 30_000) {}

  private async rpc(method: string, params: Record<string, unknown>, notification = false): Promise<any> {
    const body = notification ? { jsonrpc: "2.0", method, params } : { jsonrpc: "2.0", id: ++this.id, method, params };
    const r = await fetch(this.url, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(this.timeoutMs),
    });
    if (notification) return null;
    if (r.status === 429) throw new Error(`rate limited by the server; retry after ${r.headers.get("retry-after") ?? "a few"} s`);
    if (!r.ok) throw new Error(`MCP ${method}: HTTP ${r.status}`);
    const j = (await r.json()) as { result?: unknown; error?: { message?: string } };
    if (j.error) throw new Error(`MCP ${method}: ${j.error.message ?? "error"}`);
    return j.result;
  }

  private init(): Promise<void> {
    this.ready ??= (async () => {
      await this.rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "predicant-example-agent", version: "0.1.0" } });
      await this.rpc("notifications/initialized", {}, true);
    })();
    return this.ready;
  }

  async tools(): Promise<string[]> {
    await this.init();
    const r = await this.rpc("tools/list", {});
    return (r.tools as { name: string }[]).map((t) => t.name);
  }

  async call<T>(tool: string, args: Record<string, unknown> = {}): Promise<T> {
    await this.init();
    const r = await this.rpc("tools/call", { name: tool, arguments: args });
    // Error text may quote third-party text: shown to the operator, never acted on.
    if (r.isError) throw new Error(`${tool} failed: ${String(r.content?.[0]?.text ?? "error").slice(0, 300)}`);
    return r.structuredContent as T;
  }
}
