import { CaretDown, Code, FileText, Globe, Handshake, Heartbeat, UsersThree, Wrench } from "@phosphor-icons/react";
import { KeyboardEvent as ReactKeyboardEvent, ReactNode, useEffect, useId, useRef, useState } from "react";
import { NavLink, useLocation } from "react-router";

/** The header's Protocol menu: how it works, how to take part, who it relies on and how it is running. */
export const PROTOCOL: ReadonlyArray<{ to: string; label: string; note: string; icon: ReactNode }> = [
  { to: "/whitepaper", label: "White paper", note: "How Predicant works, in full", icon: <FileText size={18} aria-hidden /> },
  { to: "/get-involved", label: "Get involved", note: "Every way to take part, and what each pays", icon: <Handshake size={18} aria-hidden /> },
  { to: "/agents", label: "API", note: "REST, WebSocket and MCP for apps and agents", icon: <Code size={18} aria-hidden /> },
  { to: "/build", label: "Build on Predicant", note: "How the program works, with code to start from", icon: <Wrench size={18} aria-hidden /> },
  { to: "/sources", label: "Sources", note: "Every site a market reads", icon: <Globe size={18} aria-hidden /> },
  { to: "/witnesses", label: "Witnesses", note: "Who checks web pages and signs what they saw", icon: <UsersThree size={18} aria-hidden /> },
  { to: "/health", label: "Health", note: "How the hosted service is running right now", icon: <Heartbeat size={18} aria-hidden /> },
];

/**
 * "Protocol": a disclosure that opens a short list of links. Click, tap,
 * Enter or Space opens it; Arrow keys, Home and End move through it (Arrow
 * down on the closed button opens it at the first item); Tab walks through it
 * and out; Escape closes it and returns to the button. A click or tap outside,
 * focus leaving it, or a page change closes it. The button is underlined while
 * you're on one of its pages, and that page's row is marked.
 */
export function ProtocolMenu() {
  const [open, setOpen] = useState(false);
  const loc = useLocation();
  const id = useId();
  const box = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const focusOnOpen = useRef<number | null>(null);
  const here = PROTOCOL.some((p) => p.to === loc.pathname);

  useEffect(() => setOpen(false), [loc.pathname]);

  const items = () => [...(box.current?.querySelectorAll<HTMLAnchorElement>("[data-menu-item]") ?? [])];

  useEffect(() => {
    if (!open) return;
    if (focusOnOpen.current !== null) {
      const list = items();
      list[(focusOnOpen.current + list.length) % list.length]?.focus();
      focusOnOpen.current = null;
    }
    const onDown = (e: PointerEvent) => {
      if (!box.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setOpen(false);
      if (box.current?.contains(document.activeElement)) button.current?.focus();
    };
    document.addEventListener("pointerdown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const onButtonKey = (e: ReactKeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const at = e.key === "ArrowDown" ? 0 : -1;
    if (open) {
      const list = items();
      list[(at + list.length) % list.length]?.focus();
    } else {
      focusOnOpen.current = at;
      setOpen(true);
    }
  };

  const onListKey = (e: ReactKeyboardEvent) => {
    const list = items();
    const at = list.indexOf(document.activeElement as HTMLAnchorElement);
    const go = (i: number) => {
      e.preventDefault();
      list[(i + list.length) % list.length]?.focus();
    };
    if (e.key === "ArrowDown") go(at + 1);
    else if (e.key === "ArrowUp") go(at < 0 ? -1 : at - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(-1);
  };

  return (
    <div
      ref={box}
      className="relative"
      onBlur={(e) => {
        if (open && e.relatedTarget && !box.current?.contains(e.relatedTarget as Node)) setOpen(false);
      }}
    >
      <button
        ref={button}
        type="button"
        className="navlink"
        aria-expanded={open}
        aria-controls={id}
        aria-current={here ? "true" : undefined}
        onClick={() => setOpen((o) => !o)}
        onKeyDown={onButtonKey}
      >
        Protocol
        <CaretDown size={12} className="caret" aria-hidden />
      </button>
      {open && (
        <div id={id} className="card pop-in absolute left-1/2 top-[calc(100%+14px)] z-30 w-[340px] -translate-x-1/2 p-2 shadow-2xl" style={{ background: "var(--raised)" }} onKeyDown={onListKey}>
          <ul className="grid gap-0.5" aria-label="Protocol">
            {PROTOCOL.map((p) => (
              <li key={p.to}>
                <NavLink to={p.to} className="menu-item" data-menu-item onClick={() => setOpen(false)}>
                  <span className="mt-0.5 text-muted">{p.icon}</span>
                  <span className="grid gap-0.5">
                    <span className="text-[15px] font-medium leading-snug">{p.label}</span>
                    <span className="text-[13px] leading-snug text-muted">{p.note}</span>
                  </span>
                </NavLink>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
