# Predicant gateway + web app + keeper and market-maker bots (+ the devnet agent swarm), in one image.
# Anyone can run this; nothing in it is specific to one operator.

FROM rust:1.99-bookworm AS rust
WORKDIR /src
COPY . .
# The commit being built, shown in /v1/health (deploy: --build-arg PREDICANT_COMMIT=$(git rev-parse HEAD)).
ARG PREDICANT_COMMIT=""
RUN cargo build --profile server -p predicant-gateway -p predicant-cli -p predicant-witness
# The main docs in one file for LLMs, served at /llms-full.txt (web/public/llms.txt links to it).
RUN sh scripts/build-llms-full.sh /src/llms-full.txt

FROM node:22-bookworm-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
# The white paper page imports ../docs/WHITEPAPER.md at build time; keep the same relative path (/web -> /docs).
COPY docs/WHITEPAPER.md /docs/WHITEPAPER.md
COPY docs/figures /docs/figures
ARG VITE_GATEWAY_URL=""
ARG VITE_RPC_URL="https://api.devnet.solana.com"
ARG VITE_CLUSTER="devnet"
ARG VITE_COLLATERAL_MINT=""
ARG VITE_DONATE_ADDRESS=""
# The commit, so browser error reports say which build sent them.
ARG PREDICANT_COMMIT=""
RUN VITE_COMMIT="$PREDICANT_COMMIT" npm run build
# The devnet agent swarm (web/tools/agent/swarm) as one Node file; started only when SWARM_SEED is set.
RUN npm run build:swarm

# Optional WARP fallback route for witness fetches (used only when WARP_ENABLE=1):
# wgcf registers a WARP device, wireproxy exposes it as a local SOCKS5 proxy.
# Pinned releases, verified against their published SHA-256 checksums.
FROM debian:bookworm-slim AS warp
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
WORKDIR /warp
RUN curl -fsSLo wgcf https://github.com/ViRb3/wgcf/releases/download/v2.3.1/wgcf_2.3.1_linux_amd64 \
 && echo "4fb7a136aa470ece11d17949c7db07b040ec9c604742dc8680bcf1889f85d0c8  wgcf" | sha256sum -c - \
 && curl -fsSLo wireproxy.tgz https://github.com/pufferffish/wireproxy/releases/download/v1.1.3/wireproxy_linux_amd64.tar.gz \
 && echo "e88c1d090740373fc606c1bafd81d9a5eadc642cce5667616e20e9d7a444f51c  wireproxy.tgz" | sha256sum -c - \
 && tar -xzf wireproxy.tgz wireproxy && chmod +x wgcf wireproxy

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=warp /warp/wgcf /warp/wireproxy /usr/local/bin/
WORKDIR /app
COPY --from=rust /src/target/server/predicant-gateway /src/target/server/predicant /src/target/server/predicant-witness /usr/local/bin/
COPY --from=web /web/dist /app/web
COPY --from=rust /src/llms-full.txt /app/web/llms-full.txt
# Node (same Debian base) for the devnet agent swarm, and the swarm itself.
COPY --from=web /usr/local/bin/node /usr/local/bin/node
COPY --from=web /web/dist-swarm/swarm.cjs /app/swarm.cjs
# CLI downloads served at /cli/ (install.sh picks one): the prebuilt macOS and Linux arm64
# archives from cli-dist/ (scripts/build-cli-dist.sh), plus Linux x86_64 from this build.
COPY cli-dist/ /app/web/cli/
RUN cd /app/web/cli && rm -f README.md && cp /usr/local/bin/predicant predicant \
 && tar -czf predicant-linux-x86_64.tar.gz predicant && rm predicant \
 && sha256sum predicant-linux-x86_64.tar.gz > predicant-linux-x86_64.tar.gz.sha256 \
 && ls -l /app/web/cli
# Public keys of the live end-to-end tests' wallets: start.sh adds them to the gateway's known keys.
COPY web/e2e-live/known-keys.txt /app/e2e-known-keys.txt
COPY scripts/container-start.sh /app/start.sh
# Keeps the WARP route working (started by start.sh when WARP_ENABLE=1).
COPY scripts/warp-supervisor.sh /app/warp-supervisor.sh
# One user per part. start.sh runs as root only to hand each part its own keys, then runs
# every part as its own user with no capabilities, so none can read another's keys.
RUN chmod +x /app/start.sh /app/warp-supervisor.sh \
 && for u in gateway witness keeper mm swarm seeder; do useradd --create-home --shell /usr/sbin/nologin "$u"; done
ENV PREDICANT_BIND=0.0.0.0:8080 PREDICANT_WEB_DIR=/app/web
EXPOSE 8080
CMD ["/app/start.sh"]
