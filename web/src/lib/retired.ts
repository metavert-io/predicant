/**
 * Market kinds the app no longer lists. Token-balance markets were retired: a
 * Jito bundle can move a balance in, take the reading and move it out, and
 * nobody was asking for them. Existing ones still settle on-chain and open by
 * their address; they just don't appear in any list.
 */
import type { DataSource } from "./source";
import type { RuleKind } from "./types";

export const RETIRED_KINDS: ReadonlySet<RuleKind> = new Set<RuleKind>(["token_balance"]);

/** The same source, with retired kinds left out of every market list. */
export function hideRetiredKinds<T extends DataSource>(src: T): T {
  return new Proxy(src, {
    get(target, prop) {
      if (prop === "listMarkets") {
        return async (...args: Parameters<DataSource["listMarkets"]>) => {
          const r = await target.listMarkets(...args);
          return { ...r, markets: r.markets.filter((m) => !RETIRED_KINDS.has(m.rule_kind)) };
        };
      }
      const v = Reflect.get(target, prop, target);
      return typeof v === "function" ? v.bind(target) : v;
    },
  });
}
