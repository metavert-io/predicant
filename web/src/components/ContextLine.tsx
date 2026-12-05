import { contextLine, marketContext } from "../lib/context";

type Market = Parameters<typeof marketContext>[0];

/**
 * What the market is about, in one plain sentence under its question (lib/context.ts):
 * from the market's sources and rule, never AI-written. Nothing when there's nothing to say.
 */
export function ContextLine({ m, className = "" }: { m: Market; className?: string }) {
  const line = contextLine(m);
  if (!line) return null;
  return (
    <p className={className} title={line} data-testid="market-context">
      {line}
    </p>
  );
}
