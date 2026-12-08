# syntax=docker/dockerfile:1

# ==============================================================================
# Stage 1: Build React 19 User Portal (`web-user`) & Admin Console (`web-admin`)
# ==============================================================================
FROM --platform=$BUILDPLATFORM node:22-alpine AS frontend-builder

RUN npm install -g pnpm@12 \
    && pnpm config set store-dir /pnpm/store
WORKDIR /build

COPY openapi.json ./openapi.json

# Build web-user
COPY web-user/package.json web-user/pnpm-lock.yaml web-user/pnpm-workspace.yaml web-user/.pnpmfile.cjs ./web-user/
RUN --mount=type=cache,id=pnpm-store,target=/pnpm/store \
    cd web-user && pnpm install --frozen-lockfile
COPY web-user/ ./web-user/
RUN cd web-user && pnpm run gen:api && pnpm build \
    && find dist/assets -type f \( -name '*.js' -o -name '*.css' -o -name '*.svg' -o -name '*.json' \) -size +1024c \
       -exec sh -c 'for f; do gzip -9 -c "$f" > "$f.gz"; done' _ {} +

# Build web-admin
COPY web-admin/package.json web-admin/pnpm-lock.yaml web-admin/pnpm-workspace.yaml web-admin/.pnpmfile.cjs ./web-admin/
COPY docs/patches ./docs/patches
RUN --mount=type=cache,id=pnpm-store,target=/pnpm/store \
    cd web-admin && pnpm install --frozen-lockfile
COPY web-admin/ ./web-admin/
RUN cd web-admin && pnpm run gen:api && pnpm build \
    && find dist/assets -type f \( -name '*.js' -o -name '*.css' -o -name '*.svg' -o -name '*.json' \) -size +1024c \
       -exec sh -c 'for f; do gzip -9 -c "$f" > "$f.gz"; done' _ {} +

# ==============================================================================
# Stage 2: Build Rust Workspace Release Binaries (`xboard-api`, `xboard-cli`)
# ==============================================================================
FROM rust:1-bookworm AS rust-builder

ARG TARGETARCH

RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY migrations/ ./migrations/
COPY rules/ ./rules/
COPY crates/ ./crates/

RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=cargo-target-${TARGETARCH},target=/src/target,sharing=locked \
    cargo build --release --locked --package xboard-api --bin xboard-api --bin xboard-cli \
    && mkdir -p /out \
    && cp /src/target/release/xboard-api /out/xboard-api \
    && cp /src/target/release/xboard-cli /out/xboard-cli \
    && strip /out/xboard-api /out/xboard-cli

# ==============================================================================
# Stage 3: Minimal Production Runtime (`debian:bookworm-slim`)
# ==============================================================================
FROM debian:bookworm-slim AS runtime

LABEL org.opencontainers.image.title="Xboard Rust" \
      org.opencontainers.image.description="High-performance Rust + PostgreSQL + React 19 proxy panel" \
      org.opencontainers.image.source="https://github.com/huangming774/rust-xboard" \
      org.opencontainers.image.url="https://github.com/huangming774/rust-xboard" \
      org.opencontainers.image.licenses="MIT"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 xboard \
    && useradd --system --uid 10001 --gid xboard --create-home --home-dir /app xboard

WORKDIR /app

COPY --from=rust-builder /out/xboard-api /usr/local/bin/xboard-api
COPY --from=rust-builder /out/xboard-cli /usr/local/bin/xboard-cli
COPY --from=rust-builder /src/migrations /app/migrations
COPY --from=rust-builder /src/rules /app/rules
COPY --from=frontend-builder /build/web-user/dist /app/web-user/dist
COPY --from=frontend-builder /build/web-admin/dist /app/web-admin/dist

RUN chown -R xboard:xboard /app

USER xboard

ENV APP_HOST=0.0.0.0 \
    APP_PORT=7001 \
    WEB_USER_DIST=/app/web-user/dist \
    WEB_ADMIN_DIST=/app/web-admin/dist \
    RUST_LOG=info,xboard_core=info,xboard_api=info

EXPOSE 7001

HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:7001/api/v1/health || exit 1

CMD ["xboard-api"]
