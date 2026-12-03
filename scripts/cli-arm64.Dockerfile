# Linux arm64 build of the predicant CLI, for scripts/build-cli-dist.sh (same Rust image as the main Dockerfile).
FROM rust:1.99-bookworm
WORKDIR /src
COPY . .
RUN cargo build --profile server -p predicant-cli && cp target/server/predicant /predicant
