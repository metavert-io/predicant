# Predicant gateway + web app + keeper and market-maker bots, in one image.
# Anyone can run this; nothing in it is specific to one operator.

FROM rust:1.99-bookworm AS rust
WORKDIR /src
COPY . .
RUN cargo build --profile server -p predicant-gateway -p predicant-cli

FROM node:22-bookworm-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
ARG VITE_GATEWAY_URL=""
ARG VITE_RPC_URL="https://api.devnet.solana.com"
ARG VITE_CLUSTER="devnet"
ARG VITE_COLLATERAL_MINT=""
RUN npm run build

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust /src/target/server/predicant-gateway /src/target/server/predicant /usr/local/bin/
COPY --from=web /web/dist /app/web
COPY scripts/container-start.sh /app/start.sh
RUN chmod +x /app/start.sh && useradd -m predicant
USER predicant
ENV PREDICANT_BIND=0.0.0.0:8080 PREDICANT_WEB_DIR=/app/web
EXPOSE 8080
CMD ["/app/start.sh"]
