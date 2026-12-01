# syntax=docker/dockerfile:1

# ==============================================================================
# Stage 1: Build React 19 User Portal (`web-user`) & Admin Console (`web-admin`)
# ==============================================================================
FROM node:22-alpine AS frontend-builder

RUN corepack enable && corepack prepare pnpm@latest --activate
WORKDIR /build

COPY openapi.json ./openapi.json

# Build web-user
COPY web-user/package.json web-user/pnpm-lock.yaml web-user/pnpm-workspace.yaml ./web-user/
RUN cd web-user && pnpm install --frozen-lockfile
COPY web-user/ ./web-user/
RUN cd web-user && pnpm run gen:api && pnpm build

# Build web-admin
COPY web-admin/package.json web-admin/pnpm-lock.yaml web-admin/pnpm-workspace.yaml ./web-admin/
RUN cd web-admin && pnpm install --frozen-lockfile
COPY web-admin/ ./web-admin/
RUN cd web-admin && pnpm run gen:api && pnpm build

# ==============================================================================
# Stage 2: Build Rust Workspace Release Binary (`xboard-api`)
# ==============================================================================
FROM rust:1-bookworm AS rust-builder

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY migrations/ ./migrations/
COPY rules/ ./rules/
COPY crates/ ./crates/

RUN cargo build --release --package xboard-api --bin xboard-api --bin xboard-cli

# ==============================================================================
# Stage 3: Minimal Production Runtime (`debian:bookworm-slim`)
# ==============================================================================
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 xboard \
    && useradd --system --uid 10001 --gid xboard --create-home --home-dir /app xboard

WORKDIR /app

COPY --from=rust-builder /src/target/release/xboard-api /usr/local/bin/xboard-api
COPY --from=rust-builder /src/target/release/xboard-cli /usr/local/bin/xboard-cli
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
