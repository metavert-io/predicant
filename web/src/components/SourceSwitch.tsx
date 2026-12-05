import { Broadcast, CaretDown, Cube, Flask } from "@phosphor-icons/react";
import { useEffect, useRef, useState } from "react";
import { config } from "../lib/config";
import { Preference, useData } from "../lib/data";
import { useDialog } from "./Dialog";

/**
 * Where the data on screen comes from, and a manual switch. Unobtrusive: a
 * small pill in the header that opens a panel. When the gateway disappears
 * mid-session it flips to "Reading directly from Solana" and says so once.
 */
/** The header and the mobile menu each mount a switch: say each change once. */
let lastToast = { title: "", at: 0 };
function once(title: string): boolean {
  const now = Date.now();
  if (lastToast.title === title && now - lastToast.at < 5_000) return false;
  lastToast = { title, at: now };
  return true;
}

export function SourceSwitch({ compact = false }: { compact?: boolean }) {
  const { kind, preference, setPreference, gateway, health } = useData();
  const { toast } = useDialog();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const prev = useRef(kind);
  // Only a gateway that was lost can come back. At start-up the app reads
  // through the gateway while its first health check is out; one that turns
  // out to be down at start-up wasn't lost, so that isn't news either.
  const lost = useRef(false);
  const everUp = useRef(false);
  if (gateway === "up") everUp.current = true;

  useEffect(() => {
    if (prev.current === kind) return;
    if (prev.current === "gateway" && kind === "chain" && everUp.current) {
      lost.current = true;
      if (once("lost")) toast({ title: "Gateway stopped answering", body: "Reading directly from Solana now. Trading keeps working.", tone: "info" });
    } else if (prev.current === "chain" && kind === "gateway" && preference === "auto" && lost.current) {
      lost.current = false;
      if (once("back")) toast({ title: "Gateway is back", body: "Using it again for faster reads and live updates.", tone: "ok" });
    }
    prev.current = kind;
  }, [kind, preference, toast]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const label = kind === "mock" ? "Demo data" : kind === "gateway" ? "Via gateway" : "Reading directly from Solana";
  const Icon = kind === "mock" ? Flask : kind === "gateway" ? Broadcast : Cube;
  const dot = kind === "mock" ? "var(--p-accent)" : kind === "gateway" ? "var(--yes)" : "#7fb3ff";

  return (
    <div className="relative" ref={ref}>
      <button
        type="button"
        className="flex h-9 items-center gap-2 rounded-md border border-line px-3 text-[14px] text-soft transition-colors hover:border-white/25 hover:text-ink"
        aria-expanded={open}
        aria-label={`Data source: ${label}. Change`}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="h-2 w-2 rounded-full" style={{ background: dot }} aria-hidden />
        <Icon size={16} aria-hidden />
        {!compact && <span className="whitespace-nowrap">{label}</span>}
        <CaretDown size={12} aria-hidden />
      </button>
      {open && (
        <div className="card absolute right-0 top-11 z-30 w-[320px] p-4 shadow-2xl" style={{ background: "var(--raised)" }}>
          {kind === "mock" ? (
            <div className="grid gap-2 text-[14px] text-soft">
              <p className="text-[16px] text-ink">Demo data</p>
              <p>This build shows fixtures and a simulated keeper. Nothing is sent to Solana. Build without VITE_MOCK to trade on devnet.</p>
            </div>
          ) : (
            <div className="grid gap-3">
              <p className="text-[16px]">Where this page reads from</p>
              <div className="grid gap-1" role="radiogroup" aria-label="Data source">
                {(
                  [
                    ["auto", "Automatic", config.gatewayUrl ? "Gateway when it answers, Solana otherwise" : "No gateway set: Solana RPC"],
                    ["gateway", "Gateway only", config.gatewayUrl ? "REST and live stream from the gateway" : "No gateway set in this build"],
                    ["chain", "Solana only", "Accounts read straight from RPC; transactions built here"],
                  ] as Array<[Preference, string, string]>
                ).map(([value, title, hint]) => (
                  <button
                    key={value}
                    type="button"
                    role="radio"
                    aria-checked={preference === value}
                    disabled={value === "gateway" && !config.gatewayUrl}
                    onClick={() => setPreference(value)}
                    className="flex items-start gap-3 rounded-md px-3 py-2 text-left transition-colors hover:bg-white/5 disabled:opacity-40"
                  >
                    <span className="mt-1.5 grid h-4 w-4 shrink-0 place-items-center rounded-full border border-white/40">
                      {preference === value && <span className="h-2 w-2 rounded-full bg-accent" />}
                    </span>
                    <span>
                      <span className="block text-[15px]">{title}</span>
                      <span className="block text-[14px] text-muted">{hint}</span>
                    </span>
                  </button>
                ))}
              </div>
              <div className="hair pt-3 text-[14px] text-muted">
                {config.gatewayUrl ? (
                  <>
                    Gateway{" "}
                    <span style={{ color: gateway === "up" ? "var(--yes)" : gateway === "down" ? "var(--no)" : undefined }}>
                      {gateway === "up" ? "answering" : gateway === "down" ? "not answering" : "checking"}
                    </span>
                    {health && gateway === "up" && (
                      <span className="num"> · {Math.max(0, health.rpc_slot - health.indexed_slot)} slots behind</span>
                    )}
                  </>
                ) : (
                  "No gateway in this build. Everything comes from Solana RPC."
                )}
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
