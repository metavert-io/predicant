/**
 * Market kinds the app no longer lists. Token-balance markets were retired: a
 * Jito bundle can move a balance in, take the reading and move it out, and
 * nobody was asking for them. Existing ones still settle on-chain and open by
 * their address; they just don't appear in any list (lib/listing.ts).
 */
import type { RuleKind } from "./types";

export const RETIRED_KINDS: ReadonlySet<RuleKind> = new Set<RuleKind>(["token_balance"]);
