/**
 * A minimal MCP client (streamable HTTP, JSON responses) for the gateway's
 * POST /mcp: the same calls any outside AI agent makes. Only tools/call with
 * structured results is needed.
 */

export interface McpClient {
  call<T = Record<string, unknown>>(tool: string, args?: Record<string, unknown>): Promise<T>;
}

export class HttpMcp implements McpClient {
  private id = 0;
  private ready: Promise<void> | null = null;
  constructor(
    private url: string,
    private userAgent: string,
    private timeoutMs = 30_000,
  ) {}

  private async rpc(method: string, params: Record<string, unknown>, notification = false): Promise<unknown> {
    const body = notification ? { jsonrpc: "2.0", method, params } : { jsonrpc: "2.0", id: ++this.id, method, params };
    const r = await fetch(this.url, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json, text/event-stream", "user-agent": this.userAgent },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(this.timeoutMs),
    });
    if (notification) return null;
    if (!r.ok) throw new Error(`MCP ${method}: HTTP ${r.status} ${(await r.text()).slice(0, 200)}`);
    const j = (await r.json()) as { result?: unknown; error?: { message?: string } };
    if (j.error) throw new Error(`MCP ${method}: ${j.error.message ?? JSON.stringify(j.error)}`);
    return j.result;
  }

  /** The handshake an MCP client does once (the gateway keeps no session, but agents do it). */
  private init(): Promise<void> {
    this.ready ??= (async () => {
      await this.rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "predicant-devnet-swarm", version: "0.1.0" } });
      await this.rpc("notifications/initialized", {}, true);
    })().catch((e) => {
      this.ready = null;
      throw e;
    });
    return this.ready;
  }

  async call<T>(tool: string, args: Record<string, unknown> = {}): Promise<T> {
    await this.init();
    const res = (await this.rpc("tools/call", { name: tool, arguments: args })) as { isError?: boolean; structuredContent?: T; content?: { text?: string }[] };
    if (res.isError) throw new Error(`${tool}: ${res.content?.[0]?.text ?? "error"}`);
    if (res.structuredContent !== undefined) return res.structuredContent;
    return JSON.parse(res.content?.[0]?.text ?? "null") as T;
  }
}
