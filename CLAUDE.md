# Predicant — notes for coding agents

Open prediction-market protocol on Solana. Code settles every outcome; no admin keys.

## Layout
- `programs/predicant` — Anchor 1.2.2 program (Rust). `lmsr.rs` (fixed-point LMSR), `clearing.rs`
  (pure batch clearing, shared with clients), `pyth.rs` (PriceUpdateV2 reader), `instructions/`.
- `crates/predicant-sdk` — Rust SDK: PDAs, instruction builders, decoding, quotes, plain-language rules.
  `tests/lifecycle.rs` runs the compiled program in LiteSVM.
- `crates/predicant-cli` — `predicant` CLI (every action, `--json`), keeper and market-maker bots.
- `crates/predicant-gateway` — optional Rust/axum gateway: indexer (MongoDB cache), REST + OpenAPI,
  WebSocket stream, unsigned-transaction builder, MCP server, x402 paid endpoints.
- `web/` — React + Vite + TypeScript + Tailwind app; works directly against RPC when no gateway is up.

## Build and test
```sh
export PATH=$HOME/.local/share/solana/install/active_release/bin:$PATH
anchor build                       # program + IDL (target/deploy, target/idl)
cargo test -p predicant --lib      # LMSR and clearing unit tests
cargo test -p predicant-sdk        # LiteSVM lifecycle tests (needs anchor build first)
```

## Rules
- The chain is the source of truth. MongoDB is a disposable cache rebuilt from chain (`predicant-gateway reindex`).
- Never add an admin key, protocol wallet, fee switch or pause to the program. Trading fees go to each
  market's liquidity provider; slashed stakes are half paid to the reporter and half burned.
- Keypairs and secrets never enter the repo. Devnet keys live outside the repo; secrets go through `secret exec`.
- Frontend design: use the `design-taste-frontend` skill (installed locally, see skills-lock.json).
