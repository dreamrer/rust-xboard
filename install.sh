#!/usr/bin/env bash
# ==============================================================================
# Xboard Rust — VPS One-Click Deployment & Operations Script
# Repository: https://github.com/huangming774/rust-xboard
#
# Quick Install (Interactive / Auto-Default):
#   curl -fsSL https://raw.githubusercontent.com/huangming774/rust-xboard/main/install.sh | sudo bash
#
# Non-Interactive Install Example:
#   curl -fsSL https://raw.githubusercontent.com/huangming774/rust-xboard/main/install.sh | sudo bash -s -- \
#     --email admin@example.com --port 7001 --yes
# ==============================================================================

set -euo pipefail

REPO_SLUG="${XBOARD_REPO_SLUG:-huangming774/rust-xboard}"
REPO_BRANCH="${XBOARD_REPO_BRANCH:-main}"
RAW_BASE_URL="https://raw.githubusercontent.com/${REPO_SLUG}/${REPO_BRANCH}"
DEFAULT_IMAGE="ghcr.io/${REPO_SLUG,,}:latest"
FALLBACK_IMAGE="ghcr.io/${REPO_SLUG,,}:edge"

INSTALL_DIR="${XBOARD_INSTALL_DIR:-/opt/xboard-rust}"
APP_PORT="${XBOARD_PORT:-}"
ADMIN_EMAIL="${XBOARD_ADMIN_EMAIL:-}"
ADMIN_PASSWORD="${XBOARD_ADMIN_PASSWORD:-}"
SECURE_PATH="${XBOARD_SECURE_PATH:-}"
SERVER_TOKEN="${XBOARD_SERVER_TOKEN:-}"
TRUSTED_PROXIES="${XBOARD_TRUSTED_PROXIES:-}"
XBOARD_IMAGE_OVERRIDE="${XBOARD_IMAGE:-}"
WITH_REDIS=0
BUILD_FROM_SOURCE=0
ASSUME_YES=0
PURGE_DATA=0

# PostgreSQL 17-or-older images keep the cluster at the root of the data volume mounted on
# /var/lib/postgresql/data; PostgreSQL 18+ images moved it to /var/lib/postgresql/<major>/docker
# and cannot open the old cluster. Switching an existing legacy install would therefore start an
# empty panel, so its image and mount path are pinned in .env until a dump/restore upgrade.
PG_IMAGE_DEFAULT="pgvector/pgvector:pg18"
PG_DATA_MOUNT_DEFAULT="/var/lib/postgresql"
PG_IMAGE_LEGACY="postgres:17-alpine"
PG_DATA_MOUNT_LEGACY="/var/lib/postgresql/data"
LEGACY_PG_LAYOUT=0
PG_IMAGE="$PG_IMAGE_DEFAULT"
PG_DATA_MOUNT="$PG_DATA_MOUNT_DEFAULT"

# Terminal colors
if [ -t 1 ]; then
  C_RESET='\033[0m'
  C_BOLD='\033[1m'
  C_CYAN='\033[36m'
  C_GREEN='\033[32m'
  C_YELLOW='\033[33m'
  C_RED='\033[31m'
else
  C_RESET=''
  C_BOLD=''
  C_CYAN=''
  C_GREEN=''
  C_YELLOW=''
  C_RED=''
fi

info()  { printf "${C_CYAN}[INFO]${C_RESET} %s\n" "$*"; }
ok()    { printf "${C_GREEN}[ OK ]${C_RESET} %s\n" "$*"; }
warn()  { printf "${C_YELLOW}[WARN]${C_RESET} %s\n" "$*" >&2; }
err()   { printf "${C_RED}[ERR ]${C_RESET} %s\n" "$*" >&2; }
die()   { err "$*"; exit 1; }

print_help() {
  cat <<'EOF'
Xboard Rust — VPS 一键安装与运维脚本

用法:
  install.sh [命令] [选项]

命令:
  install                     一键安装并初始化 Xboard Rust（默认命令）
  update                      拉取最新镜像并平滑升级重启容器
  status                      查看容器运行状态与 API 健康检查
  logs                        实时查看 xboard-rust 运行日志
  restart | start | stop      重启 / 启动 / 停止面板容器
  enable-redis                部署并接入 Redis 容器（随后在后台开启热缓存开关）
  reset-password <邮箱> [密码] 重置指定管理员或用户密码
  cli <子命令...>              透传执行容器内 xboard-cli 运维命令
  uninstall [--purge]         停止并移除容器（加 --purge 同时删除数据库卷与安装目录）
  help                        显示本帮助信息

安装选项 (用于 install):
  --dir <路径>                安装目录 (默认: /opt/xboard-rust)
  --port <端口>               面板 HTTP/WS 监听端口 (默认: 7001)
  --email <邮箱>              初始管理员邮箱 (默认: admin@example.com)
  --password <密码>           初始管理员密码 (未指定则自动生成高强度随机密码)
  --secure-path <路径>        自定义管理后台隐藏路径 (未指定则自动随机生成)
  --server-token <密钥>       自定义节点通信密钥 (未指定则自动随机生成)
  --trusted-proxies <CIDRs>   可信反向代理 CIDR 列表 (如 127.0.0.1/32,172.16.0.0/12)
  --image <镜像>              指定容器镜像地址
  --with-redis                同时部署 Redis 7 容器并预填 REDIS_URL
  --build                     拉取完整源码并在本机编译 Docker 镜像
  -y, --yes                   非交互模式，全部使用默认值或已传参数
EOF
}

require_root() {
  if [ "$(id -u)" -ne 0 ]; then
    die "请使用 root 权限运行本脚本（例如: sudo bash install.sh 或切换至 root 用户）。"
  fi
}

require_linux() {
  local os
  os="$(uname -s 2>/dev/null || echo unknown)"
  if [ "$os" != "Linux" ]; then
    die "本一键部署脚本仅支持 Linux 服务器环境（当前系统: ${os}）。"
  fi
}

rand_hex() {
  local bytes="${1:-24}"
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex "$bytes"
  else
    od -An -N "$bytes" -tx1 /dev/urandom | tr -d ' \n'
  fi
}

rand_password() {
  # Generates a URL/shell-friendly 20-char strong password
  local raw
  raw="$(rand_hex 16)"
  printf "Xb-%s" "${raw:0:18}"
}

ensure_base_tools() {
  local missing=()
  command -v curl >/dev/null 2>&1 || missing+=("curl")
  command -v ca-certificates >/dev/null 2>&1 || true

  if [ "${#missing[@]}" -eq 0 ] && { [ "$BUILD_FROM_SOURCE" -eq 0 ] || command -v git >/dev/null 2>&1; }; then
    return 0
  fi

  info "正在安装基础系统依赖包..."
  if command -v apt-get >/dev/null 2>&1; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq curl ca-certificates openssl git
  elif command -v dnf >/dev/null 2>&1; then
    dnf install -y -q curl ca-certificates openssl git
  elif command -v yum >/dev/null 2>&1; then
    yum install -y -q curl ca-certificates openssl git
  elif command -v pacman >/dev/null 2>&1; then
    pacman -Sy --noconfirm curl ca-certificates openssl git
  elif command -v apk >/dev/null 2>&1; then
    apk add --no-cache curl ca-certificates openssl git bash
  else
    command -v curl >/dev/null 2>&1 || die "未检测到包管理器，请先手动安装 curl。"
  fi
}

ensure_docker() {
  if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then
    if ! docker info >/dev/null 2>&1; then
      if command -v systemctl >/dev/null 2>&1; then
        info "正在启动 Docker 服务..."
        systemctl enable --now docker
      elif command -v rc-service >/dev/null 2>&1; then
        rc-service docker start
      fi
    fi
    docker info >/dev/null 2>&1 || die "Docker 守护进程未正常运行，请检查 docker 服务状态。"
    ok "已检测到 Docker 与 Docker Compose 插件。"
    return 0
  fi

  info "未检测到完整的 Docker / Docker Compose 环境，正在自动安装官方 Docker Engine..."
  curl -fsSL https://get.docker.com | sh

  if command -v systemctl >/dev/null 2>&1; then
    systemctl enable --now docker
  elif command -v service >/dev/null 2>&1; then
    service docker start || true
  fi

  command -v docker >/dev/null 2>&1 || die "Docker 安装失败，请手动安装后重试。"
  docker compose version >/dev/null 2>&1 || die "Docker Compose v2 插件未就绪，请安装 docker-compose-plugin 后重试。"
  ok "Docker 与 Docker Compose 安装完成。"
}

prompt_interactive_options() {
  # Only prompt when --yes is NOT set and /dev/tty is interactively accessible
  local can_prompt=0
  if [ "$ASSUME_YES" -eq 0 ] && [ -r /dev/tty ] && [ -w /dev/tty ]; then
    # Verify /dev/tty can actually be opened (containers without tty have /dev/tty device node but open fails)
    if ( : </dev/tty ) 2>/dev/null; then
      can_prompt=1
    fi
  fi

  if [ -z "$APP_PORT" ]; then
    if [ "$can_prompt" -eq 1 ]; then
      printf "请输入面板监听端口 [默认: 7001]: " >/dev/tty
      IFS= read -r input_port </dev/tty || input_port=""
      APP_PORT="${input_port:-7001}"
    else
      APP_PORT="7001"
    fi
  fi

  if ! [[ "$APP_PORT" =~ ^[0-9]+$ ]] || [ "$APP_PORT" -lt 1 ] || [ "$APP_PORT" -gt 65535 ]; then
    die "无效的端口号: ${APP_PORT}（范围须为 1-65535）。"
  fi

  if [ -z "$ADMIN_EMAIL" ]; then
    if [ "$can_prompt" -eq 1 ]; then
      printf "请输入初始管理员邮箱 [默认: admin@example.com]: " >/dev/tty
      IFS= read -r input_email </dev/tty || input_email=""
      ADMIN_EMAIL="${input_email:-admin@example.com}"
    else
      ADMIN_EMAIL="admin@example.com"
    fi
  fi

  if [ -z "$ADMIN_PASSWORD" ]; then
    if [ "$can_prompt" -eq 1 ]; then
      printf "请输入初始管理员密码 [留空自动生成随机强密码]: " >/dev/tty
      IFS= read -r input_pwd </dev/tty || input_pwd=""
      ADMIN_PASSWORD="${input_pwd:-$(rand_password)}"
    else
      ADMIN_PASSWORD="$(rand_password)"
    fi
  fi
}

read_env_var() {
  local key="$1"
  local file="$2"
  if [ -f "$file" ]; then
    grep -E "^${key}=" "$file" | tail -n 1 | cut -d'=' -f2- || true
  fi
}

upsert_env_var() {
  local key="$1"
  local val="$2"
  local file="$3"
  if grep -qE "^${key}=" "$file" 2>/dev/null; then
    local tmp="${file}.tmp.$$"
    UPSERT_KEY="$key" UPSERT_VAL="$val" awk '
      index($0, ENVIRON["UPSERT_KEY"] "=") == 1 { print ENVIRON["UPSERT_KEY"] "=" ENVIRON["UPSERT_VAL"]; next }
      { print }
    ' "$file" > "$tmp"
    mv "$tmp" "$file"
  else
    printf "%s=%s\n" "$key" "$val" >> "$file"
  fi
}

# Must run before the compose file in INSTALL_DIR is rewritten or the source tree is updated.
detect_legacy_postgres_layout() {
  LEGACY_PG_LAYOUT=0
  if [ -f "${INSTALL_DIR}/docker-compose.yml" ] \
     && grep -qE -- '- postgres_data:/var/lib/postgresql/data *$' "${INSTALL_DIR}/docker-compose.yml"; then
    LEGACY_PG_LAYOUT=1
  fi
}

resolve_postgres_layout() {
  PG_IMAGE="$PG_IMAGE_DEFAULT"
  PG_DATA_MOUNT="$PG_DATA_MOUNT_DEFAULT"
  if [ "$LEGACY_PG_LAYOUT" -eq 1 ]; then
    PG_IMAGE="$PG_IMAGE_LEGACY"
    PG_DATA_MOUNT="$PG_DATA_MOUNT_LEGACY"
  fi
}

pin_postgres_layout() {
  local env_file="$1"
  resolve_postgres_layout
  local pinned=0
  if [ -z "$(read_env_var "POSTGRES_IMAGE" "$env_file")" ]; then
    upsert_env_var "POSTGRES_IMAGE" "$PG_IMAGE" "$env_file"
    pinned=1
  fi
  if [ -z "$(read_env_var "POSTGRES_DATA_MOUNT" "$env_file")" ]; then
    upsert_env_var "POSTGRES_DATA_MOUNT" "$PG_DATA_MOUNT" "$env_file"
    pinned=1
  fi
  if [ "$pinned" -eq 1 ] && [ "$LEGACY_PG_LAYOUT" -eq 1 ]; then
    warn "检测到 PostgreSQL 17 旧版数据卷：已固定原镜像 ${PG_IMAGE_LEGACY} 与挂载路径，现有数据保持不变。"
    warn "PostgreSQL 18 无法直接打开旧数据目录；如需升级（含 pgvector），请按 README「升级已有部署到 PostgreSQL 18」导出后重新导入。"
  fi
}

write_postgres_init_script() {
  mkdir -p "${INSTALL_DIR}/deploy/postgres"
  cat <<'EOSCRIPT' > "${INSTALL_DIR}/deploy/postgres/01-init-roles.sh"
#!/bin/sh
set -eu

MIGRATOR_USER="${POSTGRES_MIGRATOR_USER:-xboard_migrator}"
MIGRATOR_PASSWORD="${POSTGRES_MIGRATOR_PASSWORD:-${POSTGRES_PASSWORD}}"
APP_USER="${POSTGRES_APP_USER:-xboard_app}"
APP_PASSWORD="${POSTGRES_APP_PASSWORD:-${POSTGRES_PASSWORD}}"

psql -v ON_ERROR_STOP=1 \
     --username "$POSTGRES_USER" \
     --dbname "$POSTGRES_DB" \
     -v migrator_user="$MIGRATOR_USER" \
     -v migrator_password="$MIGRATOR_PASSWORD" \
     -v app_user="$APP_USER" \
     -v app_password="$APP_PASSWORD" \
     -v target_db="$POSTGRES_DB" <<'EOSQL'
SELECT 'CREATE EXTENSION IF NOT EXISTS vector'
WHERE EXISTS (SELECT 1 FROM pg_available_extensions WHERE name = 'vector') \gexec

SELECT format(
    'CREATE ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION PASSWORD %L',
    :'migrator_user', :'migrator_password'
)
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = :'migrator_user') \gexec

SELECT format(
    'CREATE ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION PASSWORD %L',
    :'app_user', :'app_password'
)
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = :'app_user') \gexec

SELECT format('REVOKE CREATE ON SCHEMA public FROM PUBLIC') \gexec
SELECT format('ALTER DATABASE %I OWNER TO %I', :'target_db', :'migrator_user') \gexec
SELECT format('ALTER SCHEMA public OWNER TO %I', :'migrator_user') \gexec

SELECT format('GRANT CONNECT ON DATABASE %I TO %I', :'target_db', :'app_user') \gexec
SELECT format('GRANT USAGE ON SCHEMA public TO %I', :'app_user') \gexec
SELECT format('GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO %I', :'app_user') \gexec
SELECT format('GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA public TO %I', :'app_user') \gexec

SELECT format(
    'ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA public GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO %I',
    :'migrator_user', :'app_user'
) \gexec
SELECT format(
    'ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA public GRANT USAGE, SELECT, UPDATE ON SEQUENCES TO %I',
    :'migrator_user', :'app_user'
) \gexec
EOSQL
EOSCRIPT
  chmod 0755 "${INSTALL_DIR}/deploy/postgres/01-init-roles.sh"
}

write_compose_file() {
  cat <<'EOCOMPOSE' > "${INSTALL_DIR}/docker-compose.yml"
services:
  postgres:
    image: ${POSTGRES_IMAGE:-pgvector/pgvector:pg18}
    container_name: xboard-postgres
    restart: unless-stopped
    environment:
      POSTGRES_USER: ${POSTGRES_ADMIN_USER:-postgres}
      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in .env}
      POSTGRES_DB: ${POSTGRES_DB:-xboard}
      POSTGRES_MIGRATOR_USER: ${POSTGRES_MIGRATOR_USER:-xboard_migrator}
      POSTGRES_MIGRATOR_PASSWORD: ${POSTGRES_MIGRATOR_PASSWORD:-${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in .env}}
      POSTGRES_APP_USER: ${POSTGRES_APP_USER:-xboard_app}
      POSTGRES_APP_PASSWORD: ${POSTGRES_APP_PASSWORD:-${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in .env}}
      TZ: ${TZ:-Asia/Shanghai}
    volumes:
      - postgres_data:${POSTGRES_DATA_MOUNT:-/var/lib/postgresql}
      - ./deploy/postgres/01-init-roles.sh:/docker-entrypoint-initdb.d/01-init-roles.sh:ro
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U $${POSTGRES_ADMIN_USER:-postgres} -d $${POSTGRES_DB:-xboard}"]
      interval: 5s
      timeout: 3s
      retries: 10
    networks:
      - xboard-net

  redis:
    image: redis:7-alpine
    container_name: xboard-redis
    profiles: ["redis"]
    restart: unless-stopped
    command: ["redis-server", "--appendonly", "yes"]
    volumes:
      - redis_data:/data
    healthcheck:
      test: ["CMD", "redis-cli", "ping"]
      interval: 5s
      timeout: 3s
      retries: 10
    networks:
      - xboard-net

  xboard-rust:
    image: ${XBOARD_IMAGE:-ghcr.io/huangming774/rust-xboard:latest}
    container_name: xboard-rust
    restart: unless-stopped
    depends_on:
      postgres:
        condition: service_healthy
    ports:
      - "${APP_PORT:-7001}:7001"
    environment:
      APP_HOST: 0.0.0.0
      APP_PORT: 7001
      DATABASE_URL: postgresql://${POSTGRES_APP_USER:-xboard_app}:${POSTGRES_APP_PASSWORD:-${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in .env}}@postgres:5432/${POSTGRES_DB:-xboard}
      MIGRATION_DATABASE_URL: postgresql://${POSTGRES_MIGRATOR_USER:-xboard_migrator}:${POSTGRES_MIGRATOR_PASSWORD:-${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in .env}}@postgres:5432/${POSTGRES_DB:-xboard}
      DATABASE_MAX_CONNECTIONS: ${DATABASE_MAX_CONNECTIONS:-32}
      DATABASE_MIN_CONNECTIONS: ${DATABASE_MIN_CONNECTIONS:-4}
      REDIS_URL: ${REDIS_URL:-}
      REDIS_NODES: ${REDIS_NODES:-}
      REDIS_NAMESPACE: ${REDIS_NAMESPACE:-}
      JWT_SECRET: ${JWT_SECRET:?JWT_SECRET must be set to a random >=32-byte secret}
      JWT_TTL_SECONDS: ${JWT_TTL_SECONDS:-604800}
      AI_CONFIG_ENCRYPTION_KEY: ${AI_CONFIG_ENCRYPTION_KEY:-}
      AI_MAX_CONCURRENT_STREAMS: ${AI_MAX_CONCURRENT_STREAMS:-4}
      TRUSTED_PROXIES: ${TRUSTED_PROXIES:-}
      CORS_ALLOWED_ORIGINS: ${CORS_ALLOWED_ORIGINS:-}
      MAX_CONCURRENT_REQUESTS: ${MAX_CONCURRENT_REQUESTS:-1024}
      NODE_REPORT_MAX_CONCURRENCY: ${NODE_REPORT_MAX_CONCURRENCY:-16}
      HEAVY_QUERY_MAX_CONCURRENCY: ${HEAVY_QUERY_MAX_CONCURRENCY:-8}
      PASSWORD_HASH_MAX_CONCURRENCY: ${PASSWORD_HASH_MAX_CONCURRENCY:-}
      TRAFFIC_DEDUP_RETENTION_HOURS: ${TRAFFIC_DEDUP_RETENTION_HOURS:-24}
      WEB_USER_DIST: /app/web-user/dist
      WEB_ADMIN_DIST: /app/web-admin/dist
      RUST_LOG: ${RUST_LOG:-info,xboard_core=info,xboard_api=info}
    networks:
      - xboard-net

volumes:
  postgres_data:
  redis_data:

networks:
  xboard-net:
    driver: bridge
EOCOMPOSE
}

prepare_install_dir() {
  mkdir -p "${INSTALL_DIR}"
  detect_legacy_postgres_layout

  if [ "$BUILD_FROM_SOURCE" -eq 1 ]; then
    if [ -f "${INSTALL_DIR}/Cargo.toml" ] && [ -d "${INSTALL_DIR}/.git" ]; then
      info "正在更新 ${INSTALL_DIR} 中的源码仓库..."
      git -C "${INSTALL_DIR}" fetch --depth=1 origin "${REPO_BRANCH}"
      git -C "${INSTALL_DIR}" reset --hard "origin/${REPO_BRANCH}"
    elif [ -f "./Cargo.toml" ] && [ -f "./Dockerfile" ] && [ "$(pwd)" = "${INSTALL_DIR}" ]; then
      info "使用当前目录源码构建: ${INSTALL_DIR}"
    else
      info "正在克隆源码仓库到 ${INSTALL_DIR}..."
      local tmp_clone="${INSTALL_DIR}.clone.$$"
      git clone --depth=1 --branch "${REPO_BRANCH}" "https://github.com/${REPO_SLUG}.git" "${tmp_clone}"
      cp -a "${tmp_clone}/." "${INSTALL_DIR}/"
      rm -rf "${tmp_clone}"
    fi
    chmod 0755 "${INSTALL_DIR}/deploy/postgres/01-init-roles.sh"
  else
    write_postgres_init_script
    if [ ! -f "${INSTALL_DIR}/Dockerfile" ]; then
      write_compose_file
    fi
  fi

  # Install management script & `xboard` CLI shortcut
  if [ -f "$0" ] && grep -q "Xboard Rust — VPS One-Click Deployment" "$0" 2>/dev/null; then
    if [ "$(cd "$(dirname "$0")" && pwd)/$(basename "$0")" != "${INSTALL_DIR}/install.sh" ]; then
      cp "$0" "${INSTALL_DIR}/install.sh"
    fi
  else
    curl -fsSL "${RAW_BASE_URL}/install.sh" -o "${INSTALL_DIR}/install.sh" || true
  fi
  if [ -f "${INSTALL_DIR}/install.sh" ]; then
    chmod 0755 "${INSTALL_DIR}/install.sh"
    mkdir -p /usr/local/bin
    ln -sf "${INSTALL_DIR}/install.sh" /usr/local/bin/xboard
  fi
}

generate_or_update_env() {
  local env_file="${INSTALL_DIR}/.env"
  local image_val="${XBOARD_IMAGE_OVERRIDE:-${DEFAULT_IMAGE}}"
  local redis_val=""
  if [ "$WITH_REDIS" -eq 1 ]; then
    redis_val="redis://redis:6379/0"
  fi

  if [ ! -f "$env_file" ]; then
    info "正在生成最小权限数据库密钥、高熵 JWT_SECRET 与 AI 配置加密密钥 (.env)..."
    local jwt_secret
    local ai_config_key
    pg_super_pwd="$(rand_hex 24)"
    pg_mig_pwd="$(rand_hex 24)"
    pg_app_pwd="$(rand_hex 24)"
    jwt_secret="$(rand_hex 32)"
    ai_config_key="$(rand_hex 32)"
    resolve_postgres_layout

    umask 077
    cat <<EOF > "$env_file"
APP_HOST=0.0.0.0
APP_PORT=${APP_PORT}
XBOARD_IMAGE=${image_val}
TZ=Asia/Shanghai

POSTGRES_ADMIN_USER=postgres
POSTGRES_IMAGE=${PG_IMAGE}
POSTGRES_DATA_MOUNT=${PG_DATA_MOUNT}
POSTGRES_PASSWORD=${pg_super_pwd}
POSTGRES_DB=xboard
POSTGRES_MIGRATOR_USER=xboard_migrator
POSTGRES_MIGRATOR_PASSWORD=${pg_mig_pwd}
POSTGRES_APP_USER=xboard_app
POSTGRES_APP_PASSWORD=${pg_app_pwd}

DATABASE_MAX_CONNECTIONS=32
DATABASE_MIN_CONNECTIONS=4

REDIS_URL=${redis_val}
REDIS_NODES=
REDIS_NAMESPACE=

JWT_SECRET=${jwt_secret}
JWT_TTL_SECONDS=604800
AI_CONFIG_ENCRYPTION_KEY=${ai_config_key}
AI_MAX_CONCURRENT_STREAMS=4

TRUSTED_PROXIES=${TRUSTED_PROXIES}
CORS_ALLOWED_ORIGINS=
MAX_CONCURRENT_REQUESTS=1024
NODE_REPORT_MAX_CONCURRENCY=16
HEAVY_QUERY_MAX_CONCURRENCY=8
PASSWORD_HASH_MAX_CONCURRENCY=
TRAFFIC_DEDUP_RETENTION_HOURS=24
RUST_LOG=info,xboard_core=info,xboard_api=info
EOF
    chmod 0600 "$env_file"
    ok "已生成安全配置文件 ${env_file} (权限 0600)。"
  else
    info "检测到已有 ${env_file}，保留现有数据库与 JWT 密钥..."
    if ! grep -Eq '^AI_CONFIG_ENCRYPTION_KEY=.+' "$env_file"; then
      upsert_env_var "AI_CONFIG_ENCRYPTION_KEY" "$(rand_hex 32)" "$env_file"
    fi
    if ! grep -Eq '^AI_MAX_CONCURRENT_STREAMS=.+' "$env_file"; then
      upsert_env_var "AI_MAX_CONCURRENT_STREAMS" "4" "$env_file"
    fi
    [ -n "$APP_PORT" ] && upsert_env_var "APP_PORT" "$APP_PORT" "$env_file"
    [ -n "$XBOARD_IMAGE_OVERRIDE" ] && upsert_env_var "XBOARD_IMAGE" "$XBOARD_IMAGE_OVERRIDE" "$env_file"
    [ -n "$TRUSTED_PROXIES" ] && upsert_env_var "TRUSTED_PROXIES" "$TRUSTED_PROXIES" "$env_file"
    pin_postgres_layout "$env_file"
    if [ "$WITH_REDIS" -eq 1 ]; then
      local existing_redis_nodes
      existing_redis_nodes="$(read_env_var "REDIS_NODES" "$env_file")"
      if [ -n "$existing_redis_nodes" ]; then
        info "检测到 REDIS_NODES，保留现有 Redis Cluster 配置，不启动内置单节点 Redis。"
      else
        upsert_env_var "REDIS_URL" "redis://redis:6379/0" "$env_file"
        upsert_env_var "REDIS_NODES" "" "$env_file"
      fi
    fi
    chmod 0600 "$env_file"
  fi
}

compose_cmd() {
  local env_file="${INSTALL_DIR}/.env"
  local redis_url
  local redis_nodes
  redis_url="$(read_env_var "REDIS_URL" "$env_file")"
  redis_nodes="$(read_env_var "REDIS_NODES" "$env_file")"
  if [ -n "$redis_nodes" ]; then
    docker compose --project-directory "${INSTALL_DIR}" -f "${INSTALL_DIR}/docker-compose.yml" "$@"
  elif [ -n "$redis_url" ]; then
    docker compose --project-directory "${INSTALL_DIR}" -f "${INSTALL_DIR}/docker-compose.yml" --profile redis "$@"
  else
    docker compose --project-directory "${INSTALL_DIR}" -f "${INSTALL_DIR}/docker-compose.yml" "$@"
  fi
}

pull_and_up_containers() {
  local env_file="${INSTALL_DIR}/.env"
  if [ "$BUILD_FROM_SOURCE" -eq 1 ]; then
    info "正在从本地源码构建并启动容器（首次编译 Rust Release 约需数分钟）..."
    compose_cmd up -d --build
    return 0
  fi

  info "正在拉取容器镜像..."
  if ! compose_cmd pull; then
    local current_img
    current_img="$(read_env_var "XBOARD_IMAGE" "$env_file")"
    if [ -z "$XBOARD_IMAGE_OVERRIDE" ] && [ "${current_img:-$DEFAULT_IMAGE}" = "$DEFAULT_IMAGE" ]; then
      warn "拉取 ${DEFAULT_IMAGE} 失败，尝试回退至 ${FALLBACK_IMAGE}..."
      upsert_env_var "XBOARD_IMAGE" "$FALLBACK_IMAGE" "$env_file"
      compose_cmd pull
    else
      die "镜像拉取失败，请检查服务器网络或使用 --build 从源码构建。"
    fi
  fi

  info "正在启动 PostgreSQL 与 Xboard Rust 容器..."
  compose_cmd up -d
}

wait_for_health() {
  local port="$1"
  local url="http://127.0.0.1:${port}/api/v1/health"
  info "正在等待数据库迁移与 API 服务就绪 (${url})..."

  local attempt=0
  local max_attempts=45
  while [ "$attempt" -lt "$max_attempts" ]; do
    if curl -fsS --max-time 2 "$url" >/dev/null 2>&1; then
      ok "Xboard Rust API 健康检查通过！"
      return 0
    fi
    attempt=$((attempt + 1))
    sleep 2
  done

  err "等待 API 就绪超时，最近 50 行容器日志如下："
  compose_cmd logs --tail=50 xboard-rust || true
  exit 1
}

detect_public_host() {
  local ip=""
  ip="$(curl -4 -fsS --max-time 3 https://api.ipify.org 2>/dev/null || curl -4 -fsS --max-time 3 https://ifconfig.me 2>/dev/null || true)"
  if [ -z "$ip" ]; then
    ip="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
  fi
  printf "%s" "${ip:-127.0.0.1}"
}

cmd_install() {
  require_linux
  require_root
  ensure_base_tools
  ensure_docker
  prompt_interactive_options
  prepare_install_dir
  generate_or_update_env

  local active_port
  active_port="$(read_env_var "APP_PORT" "${INSTALL_DIR}/.env")"
  active_port="${active_port:-7001}"

  pull_and_up_containers
  wait_for_health "$active_port"

  info "正在初始化管理员账号、后台安全路径与节点通信密钥..."
  local install_args=("install" "--email" "$ADMIN_EMAIL" "--password" "$ADMIN_PASSWORD")
  [ -n "$SECURE_PATH" ] && install_args+=("--secure-path" "$SECURE_PATH")
  [ -n "$SERVER_TOKEN" ] && install_args+=("--server-token" "$SERVER_TOKEN")

  local cli_output
  cli_output="$(compose_cmd exec -T xboard-rust xboard-cli "${install_args[@]}")"

  local host_ip parsed_secure parsed_token
  host_ip="$(detect_public_host)"
  parsed_secure="$(printf "%s\n" "$cli_output" | awk -F': ' '/后台安全路径/ {print $2}' | tr -d '\r')"
  parsed_token="$(printf "%s\n" "$cli_output" | awk -F': ' '/节点通信密钥/ {print $2}' | tr -d '\r')"

  umask 077
  cat <<EOF > "${INSTALL_DIR}/credentials.txt"
Xboard Rust 部署凭据归档 ($(date -u +"%Y-%m-%d %H:%M:%S UTC"))
============================================================
安装目录    : ${INSTALL_DIR}
用户端入口  : http://${host_ip}:${active_port}/
管理端入口  : http://${host_ip}:${active_port}${parsed_secure:-/<secure_path>}
管理员邮箱  : ${ADMIN_EMAIL}
管理员密码  : ${ADMIN_PASSWORD}
节点通信密钥: ${parsed_token}
============================================================
EOF
  chmod 0600 "${INSTALL_DIR}/credentials.txt"

  printf "\n"
  printf "${C_GREEN}${C_BOLD}============================================================${C_RESET}\n"
  printf "${C_GREEN}${C_BOLD} 🎉 Xboard Rust 部署成功！${C_RESET}\n"
  printf "${C_GREEN}${C_BOLD}============================================================${C_RESET}\n"
  printf " 安装目录    : %s\n" "${INSTALL_DIR}"
  printf " 用户端地址  : ${C_CYAN}http://%s:%s/${C_RESET}\n" "${host_ip}" "${active_port}"
  printf " 管理端地址  : ${C_CYAN}http://%s:%s%s${C_RESET}\n" "${host_ip}" "${active_port}" "${parsed_secure:-/admin}"
  printf " 管理员邮箱  : ${C_BOLD}%s${C_RESET}\n" "${ADMIN_EMAIL}"
  printf " 管理员密码  : ${C_BOLD}%s${C_RESET}\n" "${ADMIN_PASSWORD}"
  printf " 节点通信密钥: ${C_YELLOW}%s${C_RESET}\n" "${parsed_token}"
  printf " 凭据备份文件: %s (chmod 600)\n" "${INSTALL_DIR}/credentials.txt"
  printf "${C_GREEN}------------------------------------------------------------${C_RESET}\n"
  printf " 快捷运维命令:\n"
  printf "   xboard status          查看运行状态与健康检查\n"
  printf "   xboard logs            实时查看运行日志\n"
  printf "   xboard update          一键拉取新镜像并平滑更新\n"
  printf "   xboard enable-redis    一键部署 Redis 缓存容器\n"
  printf "   xboard reset-password  重置管理员或用户密码\n"
  printf "${C_GREEN}============================================================${C_RESET}\n"
}

require_installed() {
  [ -f "${INSTALL_DIR}/docker-compose.yml" ] && [ -f "${INSTALL_DIR}/.env" ] \
    || die "未在 ${INSTALL_DIR} 找到已安装的 Xboard Rust，请先执行 install。"
}

cmd_update() {
  require_root
  require_installed
  local port
  port="$(read_env_var "APP_PORT" "${INSTALL_DIR}/.env")"
  port="${port:-7001}"

  if [ -f "${INSTALL_DIR}/Dockerfile" ] && [ "$BUILD_FROM_SOURCE" -eq 1 ]; then
    detect_legacy_postgres_layout
    info "正在拉取最新源码并重新构建镜像..."
    git -C "${INSTALL_DIR}" pull --ff-only
    pin_postgres_layout "${INSTALL_DIR}/.env"
    compose_cmd up -d --build
  else
    info "正在拉取最新镜像并滚动更新容器..."
    compose_cmd pull
    compose_cmd up -d --remove-orphans
  fi
  wait_for_health "$port"
  ok "Xboard Rust 更新完成！"
}

cmd_status() {
  require_installed
  compose_cmd ps
  local port
  port="$(read_env_var "APP_PORT" "${INSTALL_DIR}/.env")"
  port="${port:-7001}"
  printf "\nAPI 健康状态 (127.0.0.1:%s): " "$port"
  if curl -fsS --max-time 2 "http://127.0.0.1:${port}/api/v1/health"; then
    printf "\n"
  else
    printf "未就绪\n"
  fi
}

cmd_enable_redis() {
  require_root
  require_installed
  local redis_nodes
  redis_nodes="$(read_env_var "REDIS_NODES" "${INSTALL_DIR}/.env")"
  if [ -n "$redis_nodes" ]; then
    info "检测到 REDIS_NODES，保留现有 Redis Cluster 配置，不启动内置单节点 Redis..."
  else
    upsert_env_var "REDIS_URL" "redis://redis:6379/0" "${INSTALL_DIR}/.env"
    upsert_env_var "REDIS_NODES" "" "${INSTALL_DIR}/.env"
    info "正在切换到内置单节点 Redis 7 并更新 xboard-rust 环境变量..."
  fi
  compose_cmd up -d
  local port
  port="$(read_env_var "APP_PORT" "${INSTALL_DIR}/.env")"
  wait_for_health "${port:-7001}"
  ok "Redis 配置已生效！请前往管理后台「系统设置」打开「启用 Redis 缓存」开关即可无重启热生效。"
}

cmd_uninstall() {
  require_root
  require_installed
  if [ "$PURGE_DATA" -eq 1 ]; then
    warn "即将停止并删除所有容器、PostgreSQL/Redis 数据卷及 ${INSTALL_DIR} 目录！"
    compose_cmd down -v --remove-orphans
    rm -rf "${INSTALL_DIR}"
    rm -f /usr/local/bin/xboard
    ok "Xboard Rust 及全部数据已彻底移除。"
  else
    info "正在停止并移除容器（保留数据库卷与 ${INSTALL_DIR}/.env 配置）..."
    compose_cmd down --remove-orphans
    ok "容器已移除（如需连同数据库彻底清空，请追加 --purge 参数）。"
  fi
}

main() {
  local subcmd="install"
  if [ "$#" -gt 0 ]; then
    case "$1" in
      install|update|status|logs|restart|start|stop|enable-redis|reset-password|cli|uninstall|help)
        subcmd="$1"
        shift
        ;;
      -h|--help)
        print_help
        exit 0
        ;;
    esac
  fi

  case "$subcmd" in
    help)
      print_help
      exit 0
      ;;
    logs)
      require_installed
      if [ "$#" -gt 0 ]; then
        compose_cmd logs -f --tail=100 "$@"
      else
        compose_cmd logs -f --tail=100 xboard-rust
      fi
      exit 0
      ;;
    restart|start|stop)
      require_root
      require_installed
      compose_cmd "$subcmd" "$@"
      exit 0
      ;;
    reset-password)
      require_root
      require_installed
      [ "$#" -ge 1 ] || die "用法: xboard reset-password <邮箱> [新密码]"
      compose_cmd exec -T xboard-rust xboard-cli reset-password "$@"
      exit 0
      ;;
    cli)
      require_root
      require_installed
      compose_cmd exec -T xboard-rust xboard-cli "$@"
      exit 0
      ;;
  esac

  while [ "$#" -gt 0 ]; do
    case "$1" in
      --dir)
        [ "$#" -ge 2 ] || die "--dir 需要指定路径参数"
        INSTALL_DIR="$2"
        shift 2
        ;;
      --port)
        [ "$#" -ge 2 ] || die "--port 需要指定端口参数"
        APP_PORT="$2"
        shift 2
        ;;
      --email|-e)
        [ "$#" -ge 2 ] || die "--email 需要指定邮箱参数"
        ADMIN_EMAIL="$2"
        shift 2
        ;;
      --password|-p)
        [ "$#" -ge 2 ] || die "--password 需要指定密码参数"
        ADMIN_PASSWORD="$2"
        shift 2
        ;;
      --secure-path)
        [ "$#" -ge 2 ] || die "--secure-path 需要指定路径参数"
        SECURE_PATH="$2"
        shift 2
        ;;
      --server-token)
        [ "$#" -ge 2 ] || die "--server-token 需要指定密钥参数"
        SERVER_TOKEN="$2"
        shift 2
        ;;
      --trusted-proxies)
        [ "$#" -ge 2 ] || die "--trusted-proxies 需要指定 CIDR 参数"
        TRUSTED_PROXIES="$2"
        shift 2
        ;;
      --image)
        [ "$#" -ge 2 ] || die "--image 需要指定镜像地址"
        XBOARD_IMAGE_OVERRIDE="$2"
        shift 2
        ;;
      --with-redis)
        WITH_REDIS=1
        shift
        ;;
      --build|--build-from-source)
        BUILD_FROM_SOURCE=1
        shift
        ;;
      --purge)
        PURGE_DATA=1
        shift
        ;;
      -y|--yes)
        ASSUME_YES=1
        shift
        ;;
      -h|--help)
        print_help
        exit 0
        ;;
      *)
        die "未知参数: $1（运行 install.sh --help 查看可用选项）"
        ;;
    esac
  done

  case "$subcmd" in
    install)      cmd_install ;;
    update)       cmd_update ;;
    status)       cmd_status ;;
    enable-redis) cmd_enable_redis ;;
    uninstall)    cmd_uninstall ;;
  esac
}

main "$@"
