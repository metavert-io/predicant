import { contextLine, marketContext } from "../lib/context";
import { UTC } from "../lib/time";
import { useTimeZone } from "../lib/timezone";

type Market = Parameters<typeof marketContext>[0];

/**
 * What the market is about, in one plain sentence under its question (lib/context.ts):
 * from the market's sources and rule, never AI-written. Nothing when there's nothing to say.
 */
export function ContextLine({ m, className = "" }: { m: Market; className?: string }) {
  const { zone } = useTimeZone();
  const line = contextLine(m, { timeZone: zone });
  if (!line) return null;
  // The hover title: the whole line (it may be clipped), its times in UTC.
  const utcLine = zone === UTC ? line : contextLine(m, { timeZone: UTC });
  return (
    <p className={className} title={utcLine ?? line} data-testid="market-context">
      {line}
    </p>
  );
}
