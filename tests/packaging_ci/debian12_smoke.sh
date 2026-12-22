#!/bin/bash
# Debian 12 (glibc 2.36) container smoke gate for D25.
# Runs inside a plain debian:12 container; only needs bash/coreutils/tar/gzip.
# Verifies:
#  1. the compiled binary executes (dynamic loader/glibc compatibility) via --help
#  2. FPK extracts, manifest carries the independent Rust appid/version/port
#  3. cmd/main start/status/stop works against the packaged ELF on port 8999
#  4. default BIND_ADDR binds 0.0.0.0 (LAN reachable via container IPv4)
#  5. BIND_ADDR=127.0.0.1 override binds loopback only
#  6. legacy Python appdata (/vol1/@appdata/guangyapan) is never touched
#
# Usage: bash tests/packaging_ci/debian12_smoke.sh \
#          --binary <guangyapan-rs> --fpk <package.fpk> [--port 8999]

set -u

BINARY=""
FPK=""
PORT=""
APPID="guangyapan-rust"

while [ $# -gt 0 ]; do
    case "$1" in
        --binary) BINARY="${2:-}"; shift 2 ;;
        --fpk) FPK="${2:-}"; shift 2 ;;
        --port) PORT="${2:-}"; shift 2 ;;
        --appid) APPID="${2:-}"; shift 2 ;;
        *) echo "FAIL: unknown argument: $1" >&2; exit 2 ;;
    esac
done

FAILURES=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; FAILURES=$((FAILURES + 1)); }

[ -n "$BINARY" ] && [ -f "$BINARY" ] || { echo "FAIL: --binary missing/not found" >&2; exit 2; }
[ -n "$FPK" ] && [ -f "$FPK" ] || { echo "FAIL: --fpk missing/not found" >&2; exit 2; }
command -v bash >/dev/null 2>&1 || { echo "FAIL: bash missing" >&2; exit 2; }
command -v tar >/dev/null 2>&1 || { echo "FAIL: tar missing" >&2; exit 2; }

# 1. Direct binary execution proves Debian 12 glibc/loader compatibility.
if "$BINARY" --help >/tmp/gyp_help.out 2>/tmp/gyp_help.err; then
    pass "binary executes on Debian 12 glibc $(ldd --version 2>/dev/null | head -n 1)"
else
    fail "binary failed to execute: $(cat /tmp/gyp_help.err 2>/dev/null)"
fi

WORK=$(mktemp -d "${TMPDIR:-/tmp}/gyp_debian12.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
OUTER="$WORK/outer"
APP="$WORK/app"
TARGET="$WORK/target"
DATA="$WORK/var"
mkdir -p "$OUTER" "$APP" "$TARGET" "$DATA"

if tar -xzf "$FPK" -C "$OUTER" 2>/dev/null; then
    pass "FPK extracts with tar (Debian 12)"
else
    fail "FPK tar extraction failed"
fi

MANIFEST="$OUTER/manifest"
if [ -f "$MANIFEST" ]; then
    MANIFEST_APP="$(grep -m1 '^appname=' "$MANIFEST" | sed -E 's/^appname="([^"]+)".*/\1/')"
    MANIFEST_VERSION="$(grep -m1 '^version=' "$MANIFEST" | sed -E 's/^version="([^"]+)".*/\1/')"
    MANIFEST_PORT="$(grep -m1 '^service_port=' "$MANIFEST" | sed -E 's/^service_port="([^"]+)".*/\1/')"
    [ "$MANIFEST_APP" = "$APPID" ] && pass "manifest appid=$MANIFEST_APP" || fail "manifest appid=$MANIFEST_APP (expected $APPID)"
    [ -n "$MANIFEST_VERSION" ] && pass "manifest version=$MANIFEST_VERSION" || fail "manifest version empty"
    [ -n "$PORT" ] || PORT="$MANIFEST_PORT"
    [ "$MANIFEST_PORT" = "$PORT" ] && pass "manifest service_port=$MANIFEST_PORT" || fail "manifest service_port=$MANIFEST_PORT (expected $PORT)"
else
    fail "outer manifest missing"
    PORT="${PORT:-8999}"
fi

if [ -f "$OUTER/app.tgz" ]; then
    tar -xzf "$OUTER/app.tgz" -C "$APP" || fail "app.tgz extraction failed"
else
    fail "outer app.tgz missing"
fi
for script in main install_callback upgrade_callback upgrade_init uninstall_init; do
    [ -f "$OUTER/cmd/$script" ] || fail "outer cmd/$script missing"
done
[ -x "$APP/guangyapan-rs" ] || [ -f "$APP/guangyapan-rs" ] || fail "payload guangyapan-rs missing"
cp "$APP/guangyapan-rs" "$TARGET/guangyapan-rs" 2>/dev/null || true
chmod 755 "$TARGET/guangyapan-rs" 2>/dev/null || true
cp "$APP/config.example.json" "$TARGET/config.example.json" 2>/dev/null || true
cp -R "$APP/ui" "$TARGET/ui" 2>/dev/null || true

# D47: the packaged binary must report the manifest runtime version (build-time
# GYP_RUNTIME_VERSION injection) and never display the legacy 1.2.19 version.
if [ -n "${MANIFEST_VERSION:-}" ]; then
    VERSION_OUTPUT="$("$TARGET/guangyapan-rs" --version 2>/tmp/gyp_version.err | tr -d '\r')"
    case "$VERSION_OUTPUT" in
        *"$MANIFEST_VERSION"*) pass "packaged binary --version reports manifest version $MANIFEST_VERSION" ;;
        *) fail "packaged binary --version expected $MANIFEST_VERSION, got '${VERSION_OUTPUT:-<empty>}'" ;;
    esac
    case "$MANIFEST_VERSION" in
        *1.2.19*) ;;
        *)
            case "$VERSION_OUTPUT" in
                *1.2.19*) fail "packaged binary --version still reports legacy 1.2.19: $VERSION_OUTPUT" ;;
            esac
            ;;
    esac
fi

# Legacy Python package sentinel: D25 must never modify it.
LEGACY_SENTINEL_DIR="/vol1/@appdata/guangyapan"
LEGACY_SENTINEL="$LEGACY_SENTINEL_DIR/config.json"
if mkdir -p "$LEGACY_SENTINEL_DIR" 2>/dev/null; then
    printf '{"access_token":"LEGACY_MUST_NOT_CHANGE","port":8998}\n' > "$LEGACY_SENTINEL" 2>/dev/null || true
    LEGACY_HASH_BEFORE=$(sha256sum "$LEGACY_SENTINEL" 2>/dev/null | awk '{print $1}')
else
    LEGACY_HASH_BEFORE=""
fi

export TRIM_APPDEST="$TARGET"
export TRIM_PKGVAR="$DATA"
# Preserve the expected port for assertions while ensuring cmd/main cannot
# inherit an ambient APP_PORT/PORT/BIND_ADDR from the container environment.
SMOKE_PORT="$PORT"
unset APP_PORT PORT BIND_ADDR

port_hex() { printf '%04X' "$1"; }
http_get() {
    local path="$1" port="$2"
    exec 3<>/dev/tcp/127.0.0.1/"$port" || return 1
    printf 'GET %s HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n' "$path" >&3
    cat <&3
    exec 3<&- 3>&-
}
# Check /proc/net/tcp local address for a listening socket on $2 (state 0A).
port_listen_addr() {
    local port="$1" hex
    hex=$(port_hex "$port")
    awk -v p="$hex" '$4 == "0A" && $2 ~ (":" p "$") {print $2}' /proc/net/tcp 2>/dev/null | head -n 1
}

START_OUT="$WORK/start.out"
if bash "$OUTER/cmd/main" start >"$START_OUT" 2>&1; then
    grep -q "启动成功" "$START_OUT" && pass "cmd/main start succeeded (port $SMOKE_PORT)" || fail "cmd/main start lacked success marker: $(cat "$START_OUT")"
else
    fail "cmd/main start failed: $(cat "$START_OUT")"
    tail -n 20 "$DATA/info.log" 2>/dev/null
fi
bash "$OUTER/cmd/main" status >/dev/null 2>&1 && pass "cmd/main status running" || fail "cmd/main status not running"

# D47: runtime init log and settings API must expose the manifest version.
if [ -n "${MANIFEST_VERSION:-}" ]; then
    INIT_LINE=""
    for _ in $(seq 1 20); do
        INIT_LINE=$(grep -m1 "光鸭网盘客户端核心引擎初始化" "$DATA/app.log" 2>/dev/null || true)
        [ -n "$INIT_LINE" ] && break
        sleep 0.1
    done
    case "$INIT_LINE" in
        *"版本: $MANIFEST_VERSION"*) pass "startup log init line reports manifest version $MANIFEST_VERSION" ;;
        *) fail "startup log init line expected version $MANIFEST_VERSION, got '${INIT_LINE:-<missing>}'" ;;
    esac
    case "$MANIFEST_VERSION" in
        *1.2.19*) ;;
        *)
            case "$INIT_LINE" in
                *1.2.19*) fail "startup log init line still reports legacy 1.2.19: $INIT_LINE" ;;
            esac
            ;;
    esac
    SETTINGS_RESPONSE="$(http_get /api/settings "$SMOKE_PORT" 2>/dev/null || true)"
    if printf '%s' "$SETTINGS_RESPONSE" | grep -Eq "\"version\"[[:space:]]*:[[:space:]]*\"$MANIFEST_VERSION\""; then
        pass "GET /api/settings reports manifest version $MANIFEST_VERSION"
    else
        fail "GET /api/settings missing manifest version $MANIFEST_VERSION: $(printf '%s' "$SETTINGS_RESPONSE" | tail -c 200)"
    fi
fi

LISTEN_ADDR="$(port_listen_addr "$SMOKE_PORT")"
if [ "$LISTEN_ADDR" = "00000000:$(port_hex "$SMOKE_PORT")" ]; then
    pass "default BIND_ADDR listens on 0.0.0.0:$SMOKE_PORT"
else
    fail "default listener expected 00000000:$(port_hex "$SMOKE_PORT"), got '${LISTEN_ADDR:-none}'"
fi

# LAN reachability: connect to a non-loopback container IPv4 address.
LAN_IPS=$(awk '
    /^[[:space:]]*\|--[[:space:]]+[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+/ {
        ip=$0; sub(/^[[:space:]]*\|--[[:space:]]+/, "", ip); pending=ip; next
    }
    /\/32 host LOCAL/ { if (pending != "") print pending; pending="" }
' /proc/net/fib_trie 2>/dev/null | grep -v '^127\.' | sort -u)
LAN_OK=0
for ip in $LAN_IPS; do
    if (exec 3<>/dev/tcp/"$ip"/"$SMOKE_PORT") >/dev/null 2>&1; then
        pass "LAN reachable via container IP $ip:$SMOKE_PORT"
        LAN_OK=1
        break
    fi
done
[ "$LAN_OK" -eq 1 ] || echo "NOTE: no non-loopback IPv4 interface available for LAN connect check (listen address already verified 0.0.0.0)"

bash "$OUTER/cmd/main" stop >/dev/null 2>&1 && pass "cmd/main stop exit 0" || fail "cmd/main stop failed"
sleep 0.3
if (exec 3<>/dev/tcp/127.0.0.1/"$SMOKE_PORT") >/dev/null 2>&1; then
    fail "port $SMOKE_PORT still listening after stop"
else
    pass "port $SMOKE_PORT released after stop"
fi

# 2. BIND_ADDR=127.0.0.1 override binds loopback only.
rm -f "$DATA/config.json" "$DATA/config.json.bak"
if BIND_ADDR=127.0.0.1 bash "$OUTER/cmd/main" start >"$WORK/start-loopback.out" 2>&1; then
    pass "cmd/main start with BIND_ADDR=127.0.0.1 succeeded"
else
    fail "cmd/main start with BIND_ADDR=127.0.0.1 failed: $(cat "$WORK/start-loopback.out")"
fi
LOOPBACK_ADDR="$(port_listen_addr "$SMOKE_PORT")"
if [ "$LOOPBACK_ADDR" = "0100007F:$(port_hex "$SMOKE_PORT")" ]; then
    pass "BIND_ADDR=127.0.0.1 override listens on 127.0.0.1:$SMOKE_PORT only"
else
    fail "loopback override expected 0100007F:$(port_hex "$SMOKE_PORT"), got '${LOOPBACK_ADDR:-none}'"
fi
bash "$OUTER/cmd/main" stop >/dev/null 2>&1
sleep 0.3

# 3. Legacy Python data must be untouched.
if [ -n "${LEGACY_HASH_BEFORE:-}" ]; then
    LEGACY_HASH_AFTER=$(sha256sum "$LEGACY_SENTINEL" 2>/dev/null | awk '{print $1}')
    if [ "$LEGACY_HASH_AFTER" = "$LEGACY_HASH_BEFORE" ]; then
        pass "legacy Python @appdata/guangyapan untouched"
    else
        fail "legacy Python @appdata/guangyapan was modified"
    fi
fi

# 4. New package lifecycle scripts must not reference old appid paths/processes.
for script in "$OUTER"/cmd/*; do
    name=$(basename "$script")
    if grep -Eq '@appdata/guangyapan([^-]|$)|@appcenter/guangyapan([^-]|$)|/var/apps/guangyapan([^-]|$)|systemctl stop guangyapan([^-]|$)|main\.py' "$script"; then
        fail "cmd/$name still references legacy guangyapan appid/python paths"
    fi
done

if [ "$FAILURES" -ne 0 ]; then
    echo "RESULT: FAIL ($FAILURES failures)"
    exit 1
fi
echo "RESULT: PASS (Debian 12 container smoke, port $SMOKE_PORT)"
exit 0
