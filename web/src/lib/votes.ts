/**
 * Sealed votes for question markets. The salt never leaves the browser until
 * the voter reveals: it is kept in localStorage and offered as a file so the
 * vote can be revealed from another device.
 */
import { PublicKey } from "@solana/web3.js";
import { bytesToHex, hexToBytes, voteCommitment } from "./eventspec";

export type Choice = "yes" | "no" | "invalid";
export const CHOICE_NUM: Record<Choice, number> = { yes: 1, no: 2, invalid: 3 };

export interface SealedVote {
  market: string;
  voter: string;
  choice: Choice;
  salt: string; // hex, 32 bytes
  stake: number;
  commitment: string; // hex
  createdAt: string;
}

const storeKey = (market: string, voter: string) => `predicant.vote.${market}.${voter}`;

export function newSalt(): Uint8Array {
  const s = new Uint8Array(32);
  crypto.getRandomValues(s);
  return s;
}

export function sealVote(market: string, voter: string, choice: Choice, stake: number, salt = newSalt()): SealedVote {
  const commitment = voteCommitment(CHOICE_NUM[choice], salt, new PublicKey(voter));
  return { market, voter, choice, salt: bytesToHex(salt), stake, commitment: bytesToHex(commitment), createdAt: new Date().toISOString() };
}

export function saveVote(v: SealedVote): void {
  try {
    localStorage.setItem(storeKey(v.market, v.voter), JSON.stringify(v));
  } catch {
    /* storage blocked: the download is the copy */
  }
}

export function loadVote(market: string, voter: string): SealedVote | null {
  try {
    const raw = localStorage.getItem(storeKey(market, voter));
    return raw ? (JSON.parse(raw) as SealedVote) : null;
  } catch {
    return null;
  }
}

/** Parse a downloaded vote file; checks the salt reproduces the commitment. */
export function parseVoteFile(text: string): SealedVote {
  const v = JSON.parse(text) as SealedVote;
  const again = bytesToHex(voteCommitment(CHOICE_NUM[v.choice], hexToBytes(v.salt), new PublicKey(v.voter)));
  if (again !== v.commitment) throw new Error("This file's salt does not match its commitment.");
  return v;
}

export function downloadVote(v: SealedVote): void {
  const blob = new Blob([JSON.stringify(v, null, 2)], { type: "application/json" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = `predicant-vote-${v.market.slice(0, 8)}.json`;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 2000);
}
