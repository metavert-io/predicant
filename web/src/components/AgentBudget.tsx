/**
 * "Give an agent a budget": a Swig smart wallet owned by the visitor's passkey,
 * with one role per agent that may only use Predicant, only up to a budget,
 * only until a date (any Predicant instruction within the budget; it can't sell). The connected Solana wallet pays network fees and can
 * fund the agent wallet; it gains no control over it. See src/lib/mandate.ts.
 */
import { ArrowUUpLeft, ClockCountdown, Fingerprint, Prohibit, ShieldCheck } from "@phosphor-icons/react";
import { useConnection } from "@solana/wallet-adapter-react";
import { ComputeBudgetProgram, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import { fetchNullableSwig, type Swig } from "@swig-wallet/classic";
import { FormEvent, useCallback, useEffect, useMemo, useState } from "react";
import { config } from "../lib/config";
import { TOKEN_PROGRAM } from "../lib/constants";
import { useData, useLoad } from "../lib/data";
import { parseAmount, shortAddr, usd } from "../lib/format";
import { useTimes, When } from "../lib/timezone";
import {
  addMandateIxs,
  approveAgentIxs,
  configAddressFor,
  createWalletIxs,
  ensureAtaIx,
  MandateView,
  measureSlotSeconds,
  newestRoleId,
  newSwigId,
  nextFriday,
  OWNER_COMPUTE_UNITS,
  OWNER_ROLE_ID,
  readMandates,
  revokeIxs,
  slotsFor,
  swigRefusal,
  transferCheckedIx,
  walletAddressOf,
  withdrawIxs,
} from "../lib/mandate";
import { createPasskey, findPasskey, loadOwner, ownerPublicKey, ownerSwigId, passkeyProblem, passkeySigner, saveOwner, type PasskeyOwner } from "../lib/passkey";
import { ata } from "../lib/pda";
import { friendlyError, signAndSend, type SendProgress } from "../lib/send";
import { useActor } from "../lib/wallet";
import { CodeBlock, CopyButton } from "./CodeBlock";
import { useDialog } from "./Dialog";
import { FinalityTimer } from "./tx";
import { CASH } from "../lib/cash";
import { pollVisible } from "../lib/visible";

const DECIMALS = 6;
/** Longest single approval the passkey may give an agent; extending later starts a new window. */
const MAX_WINDOW_SECS = 90 * 86_400;

type Until = "tomorrow" | "friday" | "week" | "month";
const UNTIL: Array<[Until, string]> = [
  ["tomorrow", "1 day"],
  ["friday", "Friday"],
  ["week", "1 week"],
  ["month", "30 days"],
];

function untilDate(u: Until, zone: string, now = new Date()): Date {
  if (u === "friday") return nextFriday(now, zone);
  const days = u === "tomorrow" ? 1 : u === "week" ? 7 : 30;
  return new Date(now.getTime() + days * 86_400_000);
}

interface Account {
  swig: Swig;
  config: PublicKey;
  wallet: PublicKey;
  usdc: bigint;
  slot: bigint;
}

const PENDING = `predicant.agent-pending.${config.cluster}`;
function pendingKeys(): Record<string, { agent: string; until: number }> {
  try {
    return JSON.parse(localStorage.getItem(PENDING) ?? "{}");
  } catch {
    return {};
  }
}
function setPending(roleId: number, v: { agent: string; until: number } | null) {
  try {
    const all = pendingKeys();
    if (v) all[roleId] = v;
    else delete all[roleId];
    localStorage.setItem(PENDING, JSON.stringify(all));
  } catch {
    /* storage blocked */
  }
}

function explain(e: unknown): string {
  if (e instanceof DOMException && (e.name === "NotAllowedError" || e.name === "AbortError")) return "The passkey request was cancelled or timed out.";
  const msg = e instanceof Error ? e.message : String(e);
  return swigRefusal(msg) ?? msg;
}

export function AgentBudget() {
  const { kind, faucet } = useData();
  const actor = useActor();
  const { connection } = useConnection();
  const { confirm, toast } = useDialog();
  const [owner, setOwner] = useState<PasskeyOwner | null>(() => loadOwner());
  const [acct, setAcct] = useState<Account | null>(null);
  const [missing, setMissing] = useState(false);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [progress, setProgress] = useState<SendProgress | null>(null);
  const [slotSecs, setSlotSecs] = useState(0.4);

  // The budget is in the markets' collateral (pUSDC on devnet).
  const markets = useLoad(config.collateralMint ? null : (s) => s.listMarkets({}), [], { market: "*" });
  const mintStr = config.collateralMint ?? markets.data?.markets[0]?.collateral_mint;
  const mint = useMemo(() => (mintStr ? new PublicKey(mintStr) : null), [mintStr]);
  const problem = useMemo(() => passkeyProblem(), []);

  const refresh = useCallback(async () => {
    if (!owner || kind === "mock") return;
    try {
      const cfg = configAddressFor(ownerSwigId(owner));
      const swig = await fetchNullableSwig(connection, cfg);
      if (!swig) {
        setMissing(true);
        setAcct(null);
        return;
      }
      const wallet = await walletAddressOf(swig);
      const [usdc, slot] = await Promise.all([
        mint
          ? connection
              .getTokenAccountBalance(ata(wallet, mint, TOKEN_PROGRAM))
              .then((r) => BigInt(r.value.amount))
              .catch(() => 0n)
          : Promise.resolve(0n),
        connection.getSlot("confirmed").then(BigInt),
      ]);
      setMissing(false);
      setAcct({ swig, config: cfg, wallet, usdc, slot });
      setLoadErr(null);
    } catch (e) {
      setLoadErr(explain(e));
    }
  }, [owner, kind, connection, mint]);

  useEffect(() => {
    void refresh();
    const stopPoll = pollVisible(() => void refresh(), 15_000);
    return () => stopPoll();
  }, [refresh]);
  useEffect(() => {
    if (kind !== "mock") void measureSlotSeconds(connection).then(setSlotSecs);
  }, [connection, kind]);

  /** Run one step: busy label, errors as a toast in plain words. */
  const step = useCallback(
    async (label: string, fn: () => Promise<void>, success?: string) => {
      setBusy(label);
      setProgress(null);
      try {
        await fn();
        if (success) toast({ title: success, tone: "ok" });
        await refresh();
        return true;
      } catch (e) {
        toast({ title: "That did not go through", body: explain(e), tone: "error" });
        return false;
      } finally {
        setBusy(null);
      }
    },
    [refresh, toast],
  );

  /** One transaction paid by the connected wallet. */
  const send = useCallback(
    async (ixs: TransactionInstruction[], passkeySigned: boolean) => {
      if (!actor.signer || !actor.address) throw new Error("Connect a wallet first: it pays the network fee.");
      const tx = new Transaction({ feePayer: new PublicKey(actor.address) });
      if (passkeySigned) tx.add(ComputeBudgetProgram.setComputeUnitLimit({ units: OWNER_COMPUTE_UNITS }));
      tx.add(...ixs);
      try {
        await signAndSend(connection, actor.signer, [tx], setProgress, { telemetry: "mandate" });
      } catch (e) {
        throw new Error(swigRefusal(String(e)) ?? (await friendlyError(e, connection)));
      }
    },
    [actor, connection],
  );

  /** The owner's signature: a fresh slot, then the passkey prompt happens inside the builder. */
  const ownerSig = useCallback(async () => {
    if (!owner || !actor.address) throw new Error("Connect a wallet first: it pays the network fee.");
    return { payer: new PublicKey(actor.address), signingFn: passkeySigner(owner), currentSlot: BigInt(await connection.getSlot("confirmed")) };
  }, [owner, actor.address, connection]);

  if (kind === "mock") {
    return (
      <p className="card p-5 text-soft">
        Agent budgets run on devnet with a passkey and a smart wallet, so this demo build, which never touches the network, cannot show them. Run <span className="num">npm run dev</span>{" "}
        to try it.
      </p>
    );
  }

  const intro = (
    <p className="text-soft">
      Let an AI agent trade for you without handing it your wallet. You set the limits once with your passkey (Face ID, Touch ID or a security key) and Solana enforces them: the
      agent can only use Predicant, only up to the budget, and only until the date you pick. It can't sell or send your tokens anywhere, but within the budget it
      decides what to buy, so give it only what you'd be fine losing. You can stop it any time.
    </p>
  );

  // ---------------------------------------------------------------- no account yet
  if (!owner || missing) {
    const create = () =>
      step(
        "Creating your agent wallet",
        async () => {
          if (!mint) throw new Error(`There is no ${CASH} mint yet: create a market first, or set VITE_COLLATERAL_MINT.`);
          if (!actor.address) {
            actor.connect();
            throw new Error("Connect a wallet first: it pays the network fee.");
          }
          const id = owner ? ownerSwigId(owner) : newSwigId();
          const o = owner ?? (await createPasskey(id));
          saveOwner(o);
          setOwner(o);
          const made = await createWalletIxs({ payer: new PublicKey(actor.address), id, ownerPublicKey: ownerPublicKey(o), mint });
          await send(made.ixs, false);
        },
        "Your agent wallet is ready",
      );
    const signIn = () =>
      step("Looking for your passkey", async () => {
        const found = await findPasskey();
        const cfg = configAddressFor(Uint8Array.from(found.swigId.match(/../g)!.map((h) => parseInt(h, 16))));
        const swig = await fetchNullableSwig(connection, cfg);
        const root = swig?.findRoleById(OWNER_ROLE_ID);
        const pub = (root?.authority as { publicKeyBytes?: Uint8Array } | undefined)?.publicKeyBytes;
        if (!swig || !pub) throw new Error(`That passkey's agent wallet is not on ${config.cluster}.`);
        const o = { ...found, publicKey: Array.from(pub, (b) => b.toString(16).padStart(2, "0")).join("") };
        saveOwner(o);
        setOwner(o);
      });
    return (
      <>
        {intro}
        <div className="card grid gap-4 p-6">
          <div className="flex items-start gap-3">
            <Fingerprint size={28} style={{ color: "var(--p-accent)" }} className="shrink-0" aria-hidden />
            <div>
              <h3 className="text-[20px]">{missing ? "Finish creating your agent wallet" : "Create an agent wallet"}</h3>
              <p className="mt-1 text-[15px] text-soft">
                Your passkey owns it. Your connected wallet only pays the network fee and puts 0.06 SOL in it for the small refundable deposits Solana charges when an order
                opens a new batch.
              </p>
            </div>
          </div>
          {problem ? (
            <p className="text-[15px]" style={{ color: "var(--no)" }}>
              {problem}
            </p>
          ) : (
            <div className="flex flex-wrap gap-3">
              {actor.address ? (
                <button type="button" className="btn btn--primary" disabled={!!busy} onClick={() => void create()}>
                  <Fingerprint size={18} aria-hidden /> {busy ?? (missing ? "Finish with your passkey" : "Create with a passkey")}
                </button>
              ) : (
                <button type="button" className="btn btn--primary" onClick={actor.connect}>
                  Connect wallet to start
                </button>
              )}
              {!missing && (
                <button type="button" className="btn btn--secondary" disabled={!!busy} onClick={() => void signIn()}>
                  I already have one
                </button>
              )}
            </div>
          )}
          {progress && <FinalityTimer progress={progress} />}
        </div>
      </>
    );
  }

  // ---------------------------------------------------------------- account
  if (!acct) {
    return (
      <>
        {intro}
        {loadErr ? (
          <p className="card p-5 text-soft">
            Could not read your agent wallet: {loadErr}{" "}
            <button type="button" className="link" onClick={() => void refresh()}>
              Try again
            </button>
          </p>
        ) : (
          <div className="skel h-[180px]" />
        )}
      </>
    );
  }

  const mandates = mint ? readMandates(acct.swig, mint) : [];
  const timeAt = (slot: bigint) => Date.now() / 1000 + Number(slot - acct.slot) * slotSecs;

  return (
    <>
      {intro}
      <WalletCard
        acct={acct}
        busy={busy}
        canFaucet={!!faucet && config.cluster !== "mainnet-beta"}
        onFaucet={() => step(`Sending ${CASH}`, async () => void (await faucet!(acct.wallet.toBase58())), `100 ${CASH} sent to your agent wallet`)}
        onDeposit={(amount) =>
          step(
            `Moving ${CASH}`,
            async () => {
              if (!mint || !actor.address) throw new Error("Connect a wallet first.");
              const me = new PublicKey(actor.address);
              await send([ensureAtaIx(me, acct.wallet, mint), transferCheckedIx(me, acct.wallet, mint, amount, DECIMALS)], false);
            },
            `${CASH} moved to your agent wallet`,
          )
        }
        onWithdraw={async () => {
          if (!mint || !actor.address || acct.usdc === 0n) return;
          const ok = await confirm({
            title: `Move ${usd(acct.usdc)} ${CASH} back?`,
            body: `It goes to your connected wallet ${shortAddr(actor.address)}. Your passkey approves it. Agents keep their budgets but have nothing to spend until you add more.`,
            confirmLabel: "Move it back",
          });
          if (!ok) return;
          await step(
            "Waiting for your passkey",
            async () => send(await withdrawIxs(acct.swig, { ...(await ownerSig()), to: new PublicKey(actor.address!), mint, amount: acct.usdc, decimals: DECIMALS }), true),
            `${CASH} moved back to your wallet`,
          );
        }}
        onForget={async () => {
          if (await confirm({ title: "Sign out on this device?", body: "Your agent wallet and its budgets stay on Solana. Sign in again with the same passkey to see them." })) {
            saveOwner(null);
            setOwner(null);
            setAcct(null);
          }
        }}
      />

      <NewMandate
        busy={busy}
        taken={(k) => mandates.some((m) => m.agent === k)}
        onGive={async (agent, budget, until) => {
          if (!mint) return false;
          const window = slotsFor((until.getTime() - Date.now()) / 1000, slotSecs);
          let roleId = -1;
          let fresh: Swig | null = null;
          const added = await step("Approve the budget with your passkey (1 of 2)", async () => {
            await send(await addMandateIxs(acct.swig, { ...(await ownerSig()), ownerPublicKey: ownerPublicKey(owner), mint, budget, maxDurationSlots: slotsFor(MAX_WINDOW_SECS, slotSecs) }), true);
            fresh = await fetchNullableSwig(connection, acct.config);
            if (!fresh) throw new Error("The wallet could not be read back.");
            roleId = newestRoleId(fresh);
            // Kept on this device so the second approval can be retried if it fails.
            setPending(roleId, { agent: agent.toBase58(), until: until.getTime() });
          });
          if (!added || !fresh) return false;
          const swig: Swig = fresh;
          return step(
            "Approve the agent's key with your passkey (2 of 2)",
            async () => {
              await send(await approveAgentIxs(swig, roleId, agent, window, await ownerSig()), true);
              setPending(roleId, null);
            },
            "Your agent has its budget",
          );
        }}
      />

      {progress && <FinalityTimer progress={progress} />}

      {mandates.length > 0 && (
        <ul className="grid min-w-0 gap-3" aria-label="Agents with a budget">
          {mandates.map((m) => (
            <MandateCard
              key={m.roleId}
              m={m}
              slot={acct.slot}
              timeAt={timeAt}
              busy={busy}
              pending={pendingKeys()[m.roleId] ?? null}
              onApprove={(agent, until) =>
                step(
                  "Waiting for your passkey",
                  async () => {
                    await send(await approveAgentIxs(acct.swig, m.roleId, new PublicKey(agent), slotsFor((until - Date.now()) / 1000, slotSecs), await ownerSig()), true);
                    setPending(m.roleId, null);
                  },
                  "Time window set",
                )
              }
              onStop={async () => {
                const ok = await confirm({
                  title: "Stop this agent?",
                  body: "It cannot place any more orders. Orders it already placed still clear, and their shares or refunds come back to your agent wallet.",
                  confirmLabel: "Stop agent",
                  danger: true,
                });
                if (!ok) return;
                await step(
                  "Waiting for your passkey",
                  async () => {
                    await send(await revokeIxs(acct.swig, m.roleId, await ownerSig()), true);
                    setPending(m.roleId, null);
                  },
                  "Agent stopped",
                );
              }}
            />
          ))}
        </ul>
      )}

      <div className="grid min-w-0 gap-3">
        <p className="text-soft">
          Give your agent this wallet address. It trades with the agent tool in <span className="num">web/tools/agent</span>, signing with its own key and paying its own network fee:
        </p>
        <CodeBlock
          label="Agent commands"
          code={`npx tsx tools/agent/cli.ts key        # once: makes the agent's key
npx tsx tools/agent/cli.ts trade --swig ${acct.config.toBase58()} \\
  --market <market address> --side yes --budget 5`}
        />
      </div>
    </>
  );
}

function WalletCard({
  acct,
  busy,
  canFaucet,
  onFaucet,
  onDeposit,
  onWithdraw,
  onForget,
}: {
  acct: Account;
  busy: string | null;
  canFaucet: boolean;
  onFaucet: () => void;
  onDeposit: (amount: bigint) => void;
  onWithdraw: () => void;
  onForget: () => void;
}) {
  const [text, setText] = useState("100");
  const amount = parseAmount(text, DECIMALS);
  return (
    <div className="card grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5 p-5 sm:p-6">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 flex-1 basis-full sm:basis-0">
          <p className="label">Your agent wallet</p>
          <div className="mt-1 flex min-w-0 items-center gap-1">
            <span className="num min-w-0 truncate text-[15px]" title={acct.config.toBase58()}>
              {acct.config.toBase58()}
            </span>
            <CopyButton text={acct.config.toBase58()} label="agent wallet address" />
          </div>
          <p className="mt-1 text-[13px] text-muted">
            Funds are held at <span className="num">{shortAddr(acct.wallet.toBase58())}</span>, which only your passkey and the budgets below can move.
          </p>
        </div>
        <div className="sm:text-right">
          <p className="label">Holds</p>
          <p className="num mt-1 text-[24px]">{usd(acct.usdc)} {CASH}</p>
        </div>
      </div>
      <div className="flex flex-wrap items-end gap-3">
        <div className="field w-[170px]">
          <label htmlFor="deposit">{CASH} from your wallet</label>
          <input id="deposit" className="input input--num" inputMode="decimal" value={text} onChange={(e) => setText(e.target.value)} />
        </div>
        <button type="button" className="btn btn--secondary" disabled={!!busy || !amount} onClick={() => amount && onDeposit(amount)}>
          Add {CASH}
        </button>
        {canFaucet && (
          <button type="button" className="btn btn--secondary" disabled={!!busy} onClick={onFaucet}>
            Get 100 {CASH}
          </button>
        )}
        <button type="button" className="btn btn--secondary" disabled={!!busy || acct.usdc === 0n} onClick={onWithdraw}>
          <ArrowUUpLeft size={16} aria-hidden /> Move it back
        </button>
        <button type="button" className="btn btn--secondary ml-auto" disabled={!!busy} onClick={onForget}>
          Sign out
        </button>
      </div>
      {busy && <p className="text-[15px] text-soft" aria-live="polite">{busy}…</p>}
    </div>
  );
}

function NewMandate({
  busy,
  taken,
  onGive,
}: {
  busy: string | null;
  taken: (agent: string) => boolean;
  onGive: (agent: PublicKey, budget: bigint, until: Date) => Promise<boolean>;
}) {
  const [agentText, setAgentText] = useState("");
  const [budgetText, setBudgetText] = useState("50");
  const [until, setUntil] = useState<Until>("friday");
  const budget = parseAmount(budgetText, DECIMALS);
  const times = useTimes();
  const end = untilDate(until, times.zone);
  const agent = useMemo(() => {
    try {
      const k = new PublicKey(agentText.trim());
      return PublicKey.isOnCurve(k.toBytes()) ? k : null;
    } catch {
      return null;
    }
  }, [agentText]);
  const agentErr = agentText.trim() && !agent ? "That is not an agent's public key. The agent tool prints one with: npx tsx tools/agent/cli.ts key" : agent && taken(agent.toBase58()) ? "This agent already has a budget. Stop or extend that one instead." : null;
  const ready = agent && !agentErr && budget && budget > 0n;

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!ready) return;
    if (await onGive(agent!, budget!, end)) setAgentText("");
  }

  return (
    <form className="card grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5 p-5 sm:p-6" onSubmit={submit}>
      <div className="field">
        <label htmlFor="agent-key">Agent&apos;s public key</label>
        <input id="agent-key" className="input input--num" placeholder="The key your agent prints" value={agentText} onChange={(e) => setAgentText(e.target.value)} autoComplete="off" spellCheck={false} />
        {agentErr && <p className="field__error">{agentErr}</p>}
      </div>
      <div className="grid gap-5 sm:grid-cols-2">
        <div className="field">
          <label htmlFor="agent-budget">Budget in {CASH}</label>
          <input id="agent-budget" className="input input--num" inputMode="decimal" value={budgetText} onChange={(e) => setBudgetText(e.target.value)} />
        </div>
        <div className="field">
          <span className="field__label" id="agent-until">
            Until
          </span>
          <div className="seg w-full" role="group" aria-labelledby="agent-until">
            {UNTIL.map(([k, label]) => (
              <button key={k} type="button" className="whitespace-nowrap px-2 sm:px-3.5" aria-pressed={until === k} onClick={() => setUntil(k)} style={until === k ? { background: "var(--p-ink)" } : undefined}>
                {label}
              </button>
            ))}
          </div>
        </div>
      </div>
      <p className="flex items-start gap-2 text-[16px]">
        <ShieldCheck size={20} className="mt-0.5 shrink-0" style={{ color: "var(--yes)" }} aria-hidden />
        <span>
          Your agent can spend up to <span className="num">{budget ? usd(budget) : "…"}</span> {CASH} on Predicant markets until <When ts={end.getTime() / 1000} weekday />. You can stop it any time.
        </span>
      </p>
      <p className="text-[14px] text-muted">
        Your passkey asks twice: once for the budget, once for the agent&apos;s key and date. Each order counts the most it could cost, and money returned when an order fills
        for less does not refill the budget.
      </p>
      <div>
        <button type="submit" className="btn btn--primary" disabled={!ready || !!busy}>
          <Fingerprint size={18} aria-hidden /> {busy ?? "Approve with your passkey"}
        </button>
      </div>
    </form>
  );
}

function MandateCard({
  m,
  slot,
  timeAt,
  busy,
  pending,
  onApprove,
  onStop,
}: {
  m: MandateView;
  slot: bigint;
  timeAt: (slot: bigint) => number;
  busy: string | null;
  pending: { agent: string; until: number } | null;
  onApprove: (agent: string, until: number) => void;
  onStop: () => void;
}) {
  const active = !!m.agent && m.expirySlot > slot;
  const times = useTimes();
  const endsAt = times.dateTime(timeAt(m.expirySlot), { weekday: true });
  const sentence = !m.agent
    ? pending
      ? `Waiting for your passkey to approve ${shortAddr(pending.agent)}.`
      : "Its key was never approved. Remove it and start again."
    : active
      ? `Can spend ${usd(m.remaining)} more ${CASH} on Predicant markets until about ${endsAt}.`
      : `Its time ended about ${endsAt}. It cannot trade until you extend it; ${usd(m.remaining)} ${CASH} of its budget is left.`;
  return (
    <li className="card flex flex-wrap items-center justify-between gap-4 p-5">
      <div className="min-w-0">
        <p className="flex items-center gap-2 text-[17px]">
          <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: active ? "var(--yes)" : "var(--p-muted)" }} aria-hidden />
          Agent <span className="num">{m.agent ? shortAddr(m.agent) : pending ? shortAddr(pending.agent) : `#${m.roleId}`}</span>
        </p>
        <p className="mt-1 text-[15px] text-soft">{sentence}</p>
        {m.agent && !m.usesPredicant && <p className="mt-1 text-[14px]" style={{ color: "var(--no)" }}>This role was not made here and is not limited to Predicant.</p>}
      </div>
      <div className="flex flex-wrap gap-2">
        {(m.agent || pending) && (
          <button
            type="button"
            className="btn btn--secondary btn--sm"
            disabled={!!busy}
            onClick={() => onApprove(m.agent ?? pending!.agent, !m.agent && pending ? pending.until : Date.now() + 7 * 86_400_000)}
          >
            <ClockCountdown size={16} aria-hidden /> {m.agent ? "Extend 7 days" : "Approve key"}
          </button>
        )}
        <button type="button" className="btn btn--secondary btn--sm" disabled={!!busy} onClick={onStop}>
          <Prohibit size={16} aria-hidden /> {m.agent ? "Stop agent" : "Remove"}
        </button>
      </div>
    </li>
  );
}
