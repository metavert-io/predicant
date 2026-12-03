import { Check, Copy } from "@phosphor-icons/react";
import { useState } from "react";

export function CopyButton({ text, label, className = "" }: { text: string; label: string; className?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      aria-label={copied ? "Copied" : `Copy ${label}`}
      className={`grid h-11 w-11 shrink-0 place-items-center rounded-md text-muted transition-colors hover:bg-white/10 hover:text-ink ${className}`}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
          setCopied(true);
          setTimeout(() => setCopied(false), 1600);
        } catch {
          /* clipboard blocked */
        }
      }}
    >
      {copied ? <Check size={16} style={{ color: "var(--yes)" }} /> : <Copy size={16} />}
    </button>
  );
}

export function CodeBlock({ code, label }: { code: string; label: string }) {
  return (
    <div className="relative min-w-0">
      <pre className="code" aria-label={label}>
        {code}
      </pre>
      <CopyButton text={code} label={label} className="absolute right-1 top-1" />
    </div>
  );
}
