import { X } from "@phosphor-icons/react";
import { createContext, ReactNode, RefObject, useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";

const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** Open modals, innermost last: only the top one answers Escape and keeps the focus. */
const stack: string[] = [];

/**
 * The app's one modal shell: a dimmed backdrop and a card. Escape, a click on
 * the backdrop or `onClose` closes it; focus moves in on open, stays inside
 * while open (Tab wraps) and goes back where it was on close. The page behind
 * doesn't scroll while it's open. Put scrolling content in an element with
 * `overflow-y-auto` inside `className`'s flex column.
 */
export function Modal({
  open,
  onClose,
  labelledBy,
  initialFocus,
  className = "max-w-md p-6",
  children,
}: {
  open: boolean;
  onClose(): void;
  /** Id of the element that names the dialog (its heading). */
  labelledBy: string;
  /** What gets the focus on open; the first control otherwise. */
  initialFocus?: RefObject<HTMLElement | null>;
  className?: string;
  children: ReactNode;
}) {
  const id = useId();
  const panel = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const before = document.activeElement as HTMLElement | null;
    stack.push(id);
    document.documentElement.classList.add("modal-open");
    const first = initialFocus?.current ?? panel.current?.querySelector<HTMLElement>(FOCUSABLE) ?? panel.current;
    first?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (stack[stack.length - 1] !== id) return;
      if (e.key === "Escape") {
        e.stopPropagation();
        closeRef.current();
        return;
      }
      if (e.key !== "Tab" || !panel.current) return;
      const list = [...panel.current.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.offsetParent !== null);
      if (!list.length) return;
      const a = list[0];
      const z = list[list.length - 1];
      const inside = panel.current.contains(document.activeElement);
      if (e.shiftKey && (document.activeElement === a || !inside)) {
        e.preventDefault();
        z.focus();
      } else if (!e.shiftKey && (document.activeElement === z || !inside)) {
        e.preventDefault();
        a.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      stack.splice(stack.indexOf(id), 1);
      if (!stack.length) document.documentElement.classList.remove("modal-open");
      before?.focus?.();
    };
    // initialFocus is read once, on open.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, id]);

  if (!open) return null;
  return createPortal(
    <div className="fixed inset-0 z-50 flex items-end justify-center bg-black/60 p-4 sm:items-center" onClick={() => closeRef.current()}>
      <div
        ref={panel}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelledBy}
        tabIndex={-1}
        className={`card modal-in w-full shadow-2xl outline-none ${className}`}
        style={{ background: "var(--raised)" }}
        onClick={(e) => e.stopPropagation()}
      >
        {children}
      </div>
    </div>,
    document.body,
  );
}

interface ConfirmOptions {
  title: string;
  body?: ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
}

interface Toast {
  id: number;
  title: string;
  body?: ReactNode;
  tone?: "ok" | "error" | "info";
  /** How long it stays, in ms (6 s by default). */
  ms?: number;
}

interface DialogApi {
  confirm(opts: ConfirmOptions): Promise<boolean>;
  notify(opts: { title: string; body?: ReactNode }): Promise<void>;
  toast(t: Omit<Toast, "id">): void;
}

const DialogContext = createContext<DialogApi | null>(null);

/** Styled dialogs and toasts. The app never uses window.alert, confirm or prompt. */
export function DialogProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState<(ConfirmOptions & { kind: "confirm" | "notify"; resolve: (v: boolean) => void }) | null>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const confirmRef = useRef<HTMLButtonElement>(null);

  const confirm = useCallback(
    (opts: ConfirmOptions) =>
      new Promise<boolean>((resolve) => {
        setState({ ...opts, kind: "confirm", resolve });
      }),
    [],
  );
  const notify = useCallback(
    (opts: { title: string; body?: ReactNode }) =>
      new Promise<void>((resolve) => {
        setState({ ...opts, kind: "notify", resolve: () => resolve() });
      }),
    [],
  );
  const toast = useCallback((t: Omit<Toast, "id">) => {
    const id = Date.now() + Math.random();
    setToasts((list) => [...list.slice(-2), { ...t, id }]);
    setTimeout(() => setToasts((list) => list.filter((x) => x.id !== id)), t.ms ?? 6000);
  }, []);

  const close = useCallback(
    (value: boolean) => {
      state?.resolve(value);
      setState(null);
    },
    [state],
  );

  return (
    <DialogContext.Provider value={{ confirm, notify, toast }}>
      {children}
      <Modal open={!!state} onClose={() => close(false)} labelledBy="dialog-title" initialFocus={confirmRef}>
        {state && (
          <>
            <h2 id="dialog-title" className="text-[22px]">
              {state.title}
            </h2>
            {state.body && <div className="mt-3 text-[16px] leading-relaxed text-soft">{state.body}</div>}
            <div className="mt-6 flex flex-wrap justify-end gap-3">
              {state.kind === "confirm" && (
                <button type="button" className="btn btn--secondary" onClick={() => close(false)}>
                  {state.cancelLabel ?? "Cancel"}
                </button>
              )}
              <button ref={confirmRef} type="button" className="btn btn--primary" onClick={() => close(true)}>
                {state.kind === "confirm" ? (state.confirmLabel ?? "Confirm") : "Close"}
              </button>
            </div>
          </>
        )}
      </Modal>
      <div className="pointer-events-none fixed bottom-16 right-4 z-40 flex w-[min(380px,calc(100%-32px))] flex-col gap-2" aria-live="polite">
        {toasts.map((t) => (
          <div
            key={t.id}
            className="card pointer-events-auto flex items-start gap-3 p-4 shadow-xl"
            style={{ background: "var(--raised)", borderColor: t.tone === "error" ? "var(--no)" : t.tone === "ok" ? "color-mix(in oklab, var(--yes) 60%, transparent)" : undefined }}
            role={t.tone === "error" ? "alert" : "status"}
          >
            <div className="min-w-0 flex-1">
              <p className="font-medium">{t.title}</p>
              {t.body && <div className="mt-1 text-[14px] text-soft">{t.body}</div>}
            </div>
            <button type="button" aria-label="Close notice" className="grid h-8 w-8 place-items-center rounded-sm text-muted hover:text-ink" onClick={() => setToasts((l) => l.filter((x) => x.id !== t.id))}>
              <X size={16} />
            </button>
          </div>
        ))}
      </div>
    </DialogContext.Provider>
  );
}

export function useDialog(): DialogApi {
  const ctx = useContext(DialogContext);
  if (!ctx) throw new Error("useDialog must be used inside DialogProvider");
  return ctx;
}
