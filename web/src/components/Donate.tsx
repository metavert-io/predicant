import { Check, Copy, HandHeart, X } from "@phosphor-icons/react";
import { useEffect, useId, useRef, useState } from "react";
import { useBalances } from "../lib/balances";
import { config } from "../lib/config";
import { donationProblem, donationTx, QUICK_SOL, solToLamports } from "../lib/donate";
import { solAmount } from "../lib/format";
import { useActor } from "../lib/wallet";
import { Modal, useDialog } from "./Dialog";
import { FinalityTimer, useTx } from "./tx";

/** The footer's Donate button: connects a wallet first if needed, then opens the Donate window. */
export function DonateButton() {
  const actor = useActor();
  const [open, setOpen] = useState(false);
  const [wanted, setWanted] = useState(false);
  // Clicked before a wallet was connected: open once it is.
  useEffect(() => {
    if (wanted && actor.address) {
      setWanted(false);
      setOpen(true);
    }
  }, [wanted, actor.address]);
  const to = config.donateAddress;
  if (!to) return null;
  return (
    <>
      <button
        type="button"
        className="btn btn--secondary mt-6"
        aria-haspopup="dialog"
        onClick={() => {
          if (actor.address) setOpen(true);
          else {
            setWanted(true);
            actor.connect();
          }
        }}
      >
        <HandHeart size={18} aria-hidden /> Donate
      </button>
      {open && <DonateModal to={to} onClose={() => setOpen(false)} />}
    </>
  );
}

function DonateModal({ to, onClose }: { to: string; onClose: () => void }) {
  const { send, progress, busy, actor } = useTx();
  const { sol, reload } = useBalances();
  const { toast } = useDialog();
  const [text, setText] = useState("1");
  const [copied, setCopied] = useState(false);
  const [sent, setSent] = useState(false);
  const headId = useId();
  const fieldId = useId();
  const amountRef = useRef<HTMLInputElement>(null);
  const problem = donationProblem(text, sol);
  const lamports = solToLamports(text);
  const devnet = config.cluster !== "mainnet-beta";

  async function copy() {
    try {
      await navigator.clipboard.writeText(to);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      toast({ title: "Couldn't copy", body: "Select the address and copy it by hand.", tone: "info" });
    }
  }

  async function donate() {
    if (!actor.address || lamports === null || problem) return;
    const from = actor.address;
    const r = await send(async () => [donationTx(from, to, lamports)], { success: `Sent ${text.trim()} SOL. Thank you.` });
    if (r) {
      setSent(true);
      reload();
    }
  }

  return (
    <Modal open onClose={onClose} labelledBy={headId} initialFocus={amountRef} className="max-h-[calc(100dvh-2rem)] max-w-md overflow-y-auto p-6">
      <div className="flex items-start justify-between gap-4">
        <h2 id={headId} className="text-[22px]">
          Donate SOL
        </h2>
        <button type="button" aria-label="Close" className="-mr-2 -mt-2 grid h-11 w-11 shrink-0 place-items-center rounded-md text-muted transition-colors hover:text-ink" onClick={onClose}>
          <X size={20} aria-hidden />
        </button>
      </div>
      {devnet ? (
        <p className="mt-3 text-[15px] leading-relaxed text-soft" data-testid="devnet-note">
          These are <strong className="text-ink">{config.cluster} tokens with no value</strong>. The project's wallet pays new users' first SOL from the faucet and keeps
          the demo's bots trading; donating tops it up.
        </p>
      ) : (
        <p className="mt-3 text-[15px] leading-relaxed text-soft">Sends SOL from your wallet to the project's wallet. Thank you.</p>
      )}

      <div className="field mt-5">
        <label htmlFor={fieldId}>Amount (SOL)</label>
        <input
          ref={amountRef}
          id={fieldId}
          className="input input--num"
          inputMode="decimal"
          autoComplete="off"
          value={text}
          aria-invalid={!!problem}
          aria-describedby={`${fieldId}-hint`}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && void donate()}
        />
        <div className="mt-1 flex flex-wrap gap-2" role="group" aria-label="Quick amounts">
          {QUICK_SOL.map((q) => (
            <button key={q} type="button" className="btn btn--secondary btn--sm quick" aria-pressed={text.trim() === q} onClick={() => setText(q)}>
              {q} SOL
            </button>
          ))}
        </div>
        <span id={`${fieldId}-hint`} className={problem && text.trim() ? "field__error" : "field__hint"}>
          {problem && text.trim() ? problem : sol !== null ? `This wallet has ${solAmount(sol)} SOL.` : "Plus a tiny network fee."}
        </span>
      </div>

      <div className="mt-5">
        <p className="label">To the project's wallet</p>
        <div className="mt-1.5 flex items-center gap-2 rounded-md border border-line px-3 py-2">
          <span className="num min-w-0 flex-1 break-all text-[13px] leading-snug" data-testid="donate-address">
            {to}
          </span>
          <button type="button" className="grid h-11 w-11 shrink-0 place-items-center rounded-md text-soft transition-colors hover:text-ink" aria-label={copied ? "Copied" : "Copy address"} onClick={copy}>
            {copied ? <Check size={18} aria-hidden style={{ color: "var(--yes)" }} /> : <Copy size={18} aria-hidden />}
          </button>
        </div>
      </div>

      {progress && (
        <div className="mt-5">
          <FinalityTimer progress={progress} />
        </div>
      )}

      <div className="mt-6 flex flex-wrap justify-end gap-3">
        <button type="button" className="btn btn--secondary" onClick={onClose}>
          {sent ? "Done" : "Cancel"}
        </button>
        <button type="button" className="btn btn--primary" disabled={busy || !!problem} onClick={donate}>
          {busy ? "Sending…" : lamports !== null ? `Send ${text.trim()} SOL` : "Send"}
        </button>
      </div>
    </Modal>
  );
}
