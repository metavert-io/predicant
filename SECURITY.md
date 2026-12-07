# Security

Predicant is experimental software built for the Solana "Perps and Prediction
Markets" hackathon. It has not been audited. Use devnet.

Please report vulnerabilities privately through
[GitHub security advisories](https://github.com/metavert-io/predicant/security/advisories/new).

The program has no admin key. Once its upgrade authority is removed, nobody,
including its authors, can change it or move funds held by markets.

## Check that devnet runs this code

Both programs on devnet are reproducible builds of this repository: built in the pinned
`solana-verifiable-build` image (the same build `solana-verify build` runs), so anyone can rebuild
them and get the same bytes. The [Deployed program matches source](.github/workflows/deployed-program.yml)
workflow does this every day and on every program change to `main`, and fails if they differ.

To check it yourself (Docker and Python 3; nothing else):

```sh
git clone https://github.com/metavert-io/predicant && cd predicant
docker run --rm -v "$PWD":/build -w /build/programs/predicant \
  solanafoundation/solana-verifiable-build@sha256:2e0b78f44ee76612e9260c7c988570c5e14de6fbd93e0ab07115ec7054473b4f \
  cargo build-sbf --tools-version v1.57 --arch v3 -- \
  --config 'registries.crates-io.protocol="sparse"' --locked \
  --manifest-path /build/programs/predicant/Cargo.toml
python3 scripts/onchain-program-hash.py --file target/deploy/predicant.so
python3 scripts/onchain-program-hash.py 9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy
```

The two hashes should be equal. The second is the program on devnet, computed the way
`solana-verify get-program-hash` does, so that command gives the same answer. For the badges
program use `predicant-badges`, `predicant_badges.so` and `Cq5reR36nhGtJf1NX2DiUQhszozDLDNsmeoMerP9mdAq`.
On an Apple-silicon Mac the image runs under emulation and takes a while.

## The public devnet deployment

One container runs the gateway, the witnesses, the keeper and market-maker bots and the devnet
agent swarm. Each runs as its own user, with no capabilities and no way to gain privileges, and
gets only its own keys: the start script (`scripts/container-start.sh`) takes every key out of the
environment, writes each to a folder only its user can read, and starts the bots, witnesses and
swarm with a clean environment holding only the settings they read. Since a process can read
another's environment and files only as the same user, one part going wrong doesn't hand over the
others' keys. `scripts/test-container-start.sh` checks this in a Debian container.

The CLI installer (`install.sh`) checks each download against the site's checksum and the one
published on GitHub (release `cli`), and refuses to install if either differs. Building from source
needs neither.

## Limits in the off-chain services

These protect the services that run beside the program. They are described in
more detail in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

- Witness endpoints are registered by anyone, so the gateway, CLI and keeper
  reach them only over https on port 443, at public addresses they checked,
  without following redirects, and read at most 64 KB of each answer.
- A witness dates each statement when the page's answer finished arriving,
  so a slow answer can't be signed with an earlier time.
- The witness service limits each caller and each URL, shares one fetch
  between identical requests, keeps slots for the operator's keeper, and
  answers 429 or 503 at once when full instead of queueing without end.
- The keeper works on several markets at once with a deadline each, so slow
  witnesses on one market can't stall the others. It spends its SOL only on
  work the program pays it for, except in markets it sponsors, never pays
  for someone else's account without being paid back, and stops at a
  per-pass and per-hour budget.
- The market-maker bot trades only markets from creators it is given, with
  capped fees, fresh Pyth prices, an edge that counts the fees, and a cap on
  what it holds in each market.

## The gateway

The gateway is optional and holds no user keys. Its API is public and
unauthenticated, so it protects itself and the services behind it:

- **Rate limits.** A token bucket per client address for each kind of route,
  stricter where a request reaches Solana RPC, witnesses or a paid service;
  capped WebSocket connections; 429 with `Retry-After`
  ([docs/API.md](docs/API.md#rate-limits)).
- **Faucet (devnet only).** It runs only when the RPC's genesis hash is
  devnet's, and is capped per wallet, per client address and per hour in all,
  in claims and in SOL spent.
- **x402.** A payment carries a gateway-issued nonce for one resource in a
  memo, expires after five minutes, is simulated before the gateway sends it,
  and is served once.
- **Text written by others.** Market creators choose a market's text and
  source pages; witness operators choose their names and answers. The AI
  description treats them as data, must state the rule's own deciding value,
  links only to the market's source hosts, and is shown as an AI-written
  summary under the rule. MCP results put such text under `untrusted` fields
  and bound its length.
- **Browser headers.** A Content-Security-Policy (scripts from the gateway
  only, styles and fonts from it and Google Fonts; no framing),
  `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, a referrer
  policy and HSTS. CORS allows any origin for the public API and never
  credentials.
