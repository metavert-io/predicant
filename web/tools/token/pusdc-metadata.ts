/**
 * Give the devnet pUSDC mint a name, symbol and picture in wallets: a Metaplex
 * Token Metadata account (the standard wallets read for classic SPL tokens).
 * Without it Phantom and Backpack list pUSDC as "Unknown".
 *
 *   npx tsx tools/token/pusdc-metadata.ts --authority <mint authority keypair.json> [--dry-run]
 *
 * Creates the account if it's missing, updates it if the name, symbol or uri
 * differ, and does nothing otherwise. The mint authority signs, pays and stays
 * the metadata's update authority (mutable, so the uri can change later).
 * Devnet only: the keypair lives outside the repo.
 *
 * The uri points at public/tokens/pusdc.json, which points at
 * public/tokens/pusdc.png (rendered from tools/token/pusdc.svg with
 * `node tools/token/render.mjs tools/token/pusdc.svg public/tokens/pusdc.png`;
 * wallets show PNG reliably, SVG not everywhere).
 */
import { Connection, Keypair, PublicKey, SystemProgram, SYSVAR_RENT_PUBKEY, Transaction, TransactionInstruction } from "@solana/web3.js";
import { readFileSync } from "node:fs";
import { parseArgs } from "../agent/lib";

export const TOKEN_METADATA_PROGRAM = new PublicKey("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s");
export const PUSDC_MINT = new PublicKey("RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv");
export const PUSDC_META = {
  name: "Predicant USD (devnet)",
  symbol: "pUSDC",
  uri: "https://predicant.metavert.io/tokens/pusdc.json",
};

export function metadataAddress(mint: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([Buffer.from("metadata"), TOKEN_METADATA_PROGRAM.toBuffer(), mint.toBuffer()], TOKEN_METADATA_PROGRAM)[0];
}

const str = (s: string) => {
  const b = Buffer.from(s, "utf8");
  const len = Buffer.alloc(4);
  len.writeUInt32LE(b.length);
  return Buffer.concat([len, b]);
};

/** Borsh DataV2: name, symbol, uri, no royalties, no creators, collection or uses. */
function dataV2(m: typeof PUSDC_META): Buffer {
  return Buffer.concat([str(m.name), str(m.symbol), str(m.uri), Buffer.from([0, 0]), Buffer.from([0, 0, 0])]);
}

/** CreateMetadataAccountV3 (discriminator 33), mutable, no collection details. */
export function createIx(mint: PublicKey, authority: PublicKey, m = PUSDC_META): TransactionInstruction {
  return new TransactionInstruction({
    programId: TOKEN_METADATA_PROGRAM,
    keys: [
      { pubkey: metadataAddress(mint), isSigner: false, isWritable: true },
      { pubkey: mint, isSigner: false, isWritable: false },
      { pubkey: authority, isSigner: true, isWritable: false },
      { pubkey: authority, isSigner: true, isWritable: true },
      { pubkey: authority, isSigner: true, isWritable: false },
      { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      { pubkey: SYSVAR_RENT_PUBKEY, isSigner: false, isWritable: false },
    ],
    data: Buffer.concat([Buffer.from([33]), dataV2(m), Buffer.from([1]), Buffer.from([0])]),
  });
}

/** UpdateMetadataAccountV2 (discriminator 15): new data, everything else unchanged. */
export function updateIx(mint: PublicKey, authority: PublicKey, m = PUSDC_META): TransactionInstruction {
  return new TransactionInstruction({
    programId: TOKEN_METADATA_PROGRAM,
    keys: [
      { pubkey: metadataAddress(mint), isSigner: false, isWritable: true },
      { pubkey: authority, isSigner: true, isWritable: false },
    ],
    data: Buffer.concat([Buffer.from([15, 1]), dataV2(m), Buffer.from([0, 0, 0])]),
  });
}

/** Name, symbol and uri from a Metadata account (padding stripped). */
export function readMetadata(data: Buffer): { updateAuthority: string; mint: string; name: string; symbol: string; uri: string } {
  let o = 1;
  const key = () => {
    const k = new PublicKey(data.subarray(o, o + 32)).toBase58();
    o += 32;
    return k;
  };
  const s = () => {
    const n = data.readUInt32LE(o);
    o += 4;
    const v = data.subarray(o, o + n).toString("utf8").replace(/\0+$/, "");
    o += n;
    return v;
  };
  const updateAuthority = key();
  const mint = key();
  return { updateAuthority, mint, name: s(), symbol: s(), uri: s() };
}

async function main() {
  const { flags } = parseArgs(process.argv.slice(2));
  if (typeof flags.authority !== "string") throw new Error("--authority <mint authority keypair.json> is required");
  const rpc = typeof flags.rpc === "string" ? flags.rpc : "https://api.devnet.solana.com";
  const conn = new Connection(rpc, "confirmed");
  if ((await conn.getGenesisHash()) !== "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG") throw new Error(`${rpc} isn't Solana devnet`);
  const authority = Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(flags.authority, "utf8"))));
  const mint = PUSDC_MINT;
  const meta = metadataAddress(mint);
  console.log(`mint ${mint.toBase58()}\nmetadata account ${meta.toBase58()}`);

  const existing = await conn.getAccountInfo(meta);
  let ix: TransactionInstruction;
  if (!existing) {
    ix = createIx(mint, authority.publicKey);
    console.log("no metadata yet: creating it");
  } else {
    const now = readMetadata(existing.data);
    if (now.name === PUSDC_META.name && now.symbol === PUSDC_META.symbol && now.uri === PUSDC_META.uri) {
      console.log("already up to date:", JSON.stringify(now));
      return;
    }
    ix = updateIx(mint, authority.publicKey);
    console.log("updating:", JSON.stringify(now));
  }
  if (flags["dry-run"]) return;
  const tx = new Transaction().add(ix);
  tx.feePayer = authority.publicKey;
  tx.recentBlockhash = (await conn.getLatestBlockhash("confirmed")).blockhash;
  tx.sign(authority);
  const sig = await conn.sendRawTransaction(tx.serialize());
  await conn.confirmTransaction(sig, "confirmed");
  console.log(`signature ${sig}`);
  const after = await conn.getAccountInfo(meta);
  if (!after) throw new Error("metadata account still missing");
  console.log("now:", JSON.stringify(readMetadata(after.data)));
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : e);
  process.exit(1);
});
