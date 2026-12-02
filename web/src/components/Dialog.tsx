import { X } from "@phosphor-icons/react";
import { createContext, ReactNode, useCallback, useContext, useEffect, useRef, useState } from "react";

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
  const lastFocus = useRef<HTMLElement | null>(null);

  const confirm = useCallback(
    (opts: ConfirmOptions) =>
      new Promise<boolean>((resolve) => {
        lastFocus.current = document.activeElement as HTMLElement | null;
        setState({ ...opts, kind: "confirm", resolve });
      }),
    [],
  );
  const notify = useCallback(
    (opts: { title: string; body?: ReactNode }) =>
      new Promise<void>((resolve) => {
        lastFocus.current = document.activeElement as HTMLElement | null;
        setState({ ...opts, kind: "notify", resolve: () => resolve() });
      }),
    [],
  );
  const toast = useCallback((t: Omit<Toast, "id">) => {
    const id = Date.now() + Math.random();
    setToasts((list) => [...list.slice(-2), { ...t, id }]);
    setTimeout(() => setToasts((list) => list.filter((x) => x.id !== id)), 6000);
  }, []);

  const close = useCallback(
    (value: boolean) => {
      state?.resolve(value);
      setState(null);
      lastFocus.current?.focus?.();
    },
    [state],
  );

  useEffect(() => {
    if (!state) return;
    confirmRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [state, close]);

  return (
    <DialogContext.Provider value={{ confirm, notify, toast }}>
      {children}
      {state && (
        <div className="fixed inset-0 z-50 flex items-end justify-center bg-black/60 p-4 sm:items-center" onClick={() => close(false)}>
          <div
            role="dialog"
            aria-modal="true"
            aria-labelledby="dialog-title"
            className="card w-full max-w-md p-6 shadow-2xl"
            style={{ background: "var(--raised)" }}
            onClick={(e) => e.stopPropagation()}
          >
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
          </div>
        </div>
      )}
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
