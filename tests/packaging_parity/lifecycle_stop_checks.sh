#!/bin/bash
# Isolated lifecycle checks for packaging/rust/cmd/{main,upgrade_init,uninstall_init}.
#
# Verifies:
# - real start/status/stop with TRIM_APPDEST/TRIM_PKGVAR isolation
# - decoy processes whose argv mentions the service path / guangyapan-rs / spoofed argv0
#   survive stop (no pkill -f substring broadcast)
# - PID file removal, config/log preservation, idempotent stop
# - orphan service discovery when app.pid is missing
# - upgrade_init backup/stop and uninstall_init stop without deleting @appdata
# - shebang-script service detection via argv[1]
#
# Usage: bash tests/packaging_parity/lifecycle_stop_checks.sh <real|mock>
# Exit codes: 0 pass, 77 skipped (no service source/port busy), 1 fail.

set -u

MODE="${1:-mock}"
SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)
CMD_DIR="$REPO_ROOT/packaging/rust/cmd"
MAIN="$CMD_DIR/main"
UPGRADE_INIT="$CMD_DIR/upgrade_init"
UNINSTALL_INIT="$CMD_DIR/uninstall_init"

FAILURES=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; FAILURES=$((FAILURES + 1)); }

# Skip cleanly if port 8999 is occupied (avoid ambiguous startup tests).
if (exec 3<>/dev/tcp/127.0.0.1/8999) >/dev/null 2>&1; then
    echo "SKIP: port 8999 already in use"
    exit 77
fi

TMPROOT=$(mktemp -d "${TMPDIR:-/tmp}/gyp_lifecycle.XXXXXX") || exit 1
TARGET_DIR="$TMPROOT/target"
DATA_DIR="$TMPROOT/var"
DECOY_DIR="$TMPROOT/decoy"
mkdir -p "$TARGET_DIR" "$DATA_DIR" "$DECOY_DIR"
SERVICE_BIN="$TARGET_DIR/guangyapan-rs"
DECOY_PIDS=""
SERVICE_PIDS=""

cleanup() {
    local pid
    for pid in $DECOY_PIDS $SERVICE_PIDS; do
        kill -9 "$pid" 2>/dev/null || true
    done
    local pidfile_pid=""
    [ -f "$DATA_DIR/app.pid" ] && pidfile_pid=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
    if [ -n "$pidfile_pid" ]; then
        kill -9 "$pidfile_pid" 2>/dev/null || true
    fi
    rm -rf "$TMPROOT"
}
trap cleanup EXIT

# --- prepare a service executable ---
if [ "$MODE" = "real" ]; then
    REAL_BIN=""
    for cand in "$REPO_ROOT/target/release/guangyapan-rs.exe" \
                "$REPO_ROOT/target/release/guangyapan-rs"; do
        if [ -f "$cand" ]; then
            REAL_BIN="$cand"
            break
        fi
    done
    if [ -z "$REAL_BIN" ]; then
        echo "SKIP: built guangyapan-rs binary not found"
        exit 77
    fi
    cp "$REAL_BIN" "$SERVICE_BIN"
    chmod +x "$SERVICE_BIN"
else
    if ! command -v python3 >/dev/null 2>&1; then
        echo "SKIP: python3 not available for mock service"
        exit 77
    fi
    cat > "$SERVICE_BIN" <<'PY'
#!/usr/bin/env python3
import os
import signal
import socket
import sys
import time

port = int(os.environ.get("PORT", "8999"))
server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
server.bind(("127.0.0.1", port))
server.listen(5)


def bye(*_args):
    sys.exit(0)


signal.signal(signal.SIGTERM, bye)
signal.signal(signal.SIGINT, bye)
while True:
    try:
        conn, _ = server.accept()
        conn.close()
    except Exception:
        time.sleep(0.1)
PY
    chmod +x "$SERVICE_BIN"
fi

export TRIM_APPDEST="$TARGET_DIR"
export TRIM_PKGVAR="$DATA_DIR"
# D61: keep lifecycle checks on loopback on Windows/dev hosts; an explicit
# BIND_ADDR in the caller environment still wins (production default stays
# 0.0.0.0 in src/main.rs and packaging lifecycle scripts are unchanged).
export BIND_ADDR="${BIND_ADDR:-127.0.0.1}"
printf '{"access_token":"KEEP_ME","download_dir":"/tmp/keep"}\n' > "$DATA_DIR/config.json"
printf 'INITIAL_LOG_MARKER\n' > "$DATA_DIR/info.log"

# --- decoy processes that mention the service name/path in argv ---
# 1. argv contains the exact service binary path as a later argument.
bash -c 'sleep 120' --binary "$SERVICE_BIN" >/dev/null 2>&1 &
DECOY_1=$!
# 2. same executable basename "guangyapan-rs" in a different directory.
printf '#!/bin/bash\nsleep 120\n' > "$DECOY_DIR/guangyapan-rs"
chmod +x "$DECOY_DIR/guangyapan-rs"
"$DECOY_DIR/guangyapan-rs" >/dev/null 2>&1 &
DECOY_2=$!
# 3. spoofed argv[0] equal to the service binary path (executable is still sleep).
bash -c 'exec -a "$1" sleep 120' _ "$SERVICE_BIN" >/dev/null 2>&1 &
DECOY_3=$!
DECOY_PIDS="$DECOY_1 $DECOY_2 $DECOY_3"
# 4. Python verifier-style process whose later arguments contain --binary <service path>.
if python3 -c 'import time' >/dev/null 2>&1; then
    python3 -c 'import time; time.sleep(120)' --binary "$SERVICE_BIN" >/dev/null 2>&1 &
    DECOY_4=$!
    DECOY_PIDS="$DECOY_PIDS $DECOY_4"
fi
sleep 0.5

decoys_alive() {
    local label="$1" pid
    for pid in $DECOY_PIDS; do
        if ! kill -0 "$pid" 2>/dev/null; then
            fail "$label: decoy process $pid was killed"
            return 1
        fi
    done
    pass "$label: decoys survived ($DECOY_PIDS)"
    return 0
}
decoys_alive "setup" || true

# --- 1. real start/status/stop ---
bash "$MAIN" start > "$TMPROOT/start.out" 2>&1
START_RC=$?
if [ "$START_RC" -eq 0 ] && grep -q "启动成功" "$TMPROOT/start.out"; then
    pass "cmd/main start succeeded"
else
    fail "cmd/main start failed rc=$START_RC out=$(cat "$TMPROOT/start.out")"
fi
SERVICE_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
if [ -n "$SERVICE_PID" ] && kill -0 "$SERVICE_PID" 2>/dev/null; then
    SERVICE_PIDS="$SERVICE_PID"
    pass "pidfile recorded live service PID $SERVICE_PID"
else
    fail "pidfile missing or dead: '$SERVICE_PID'"
fi
bash "$MAIN" status >/dev/null 2>&1
[ $? -eq 0 ] && pass "status reports running" || fail "status failed after start"
grep -q "INITIAL_LOG_MARKER" "$DATA_DIR/info.log" && pass "log preserved after start" || fail "log lost after start"
[ -s "$DATA_DIR/config.json" ] && pass "config present after start" || fail "config missing after start"
cp "$DATA_DIR/config.json" "$TMPROOT/config.after_start"

bash "$MAIN" stop >/dev/null 2>&1
[ $? -eq 0 ] && pass "cmd/main stop exit 0" || fail "cmd/main stop failed"
sleep 0.3
if [ -n "$SERVICE_PID" ] && kill -0 "$SERVICE_PID" 2>/dev/null; then
    fail "service PID $SERVICE_PID still alive after stop"
else
    pass "service stopped"
fi
[ -e "$DATA_DIR/app.pid" ] && fail "pidfile not removed after stop" || pass "pidfile removed"
bash "$MAIN" status >/dev/null 2>&1
[ $? -eq 3 ] && pass "status exit 3 after stop" || fail "status did not return 3 after stop"
cmp -s "$TMPROOT/config.after_start" "$DATA_DIR/config.json" && pass "config preserved across stop" || fail "config changed by stop"
grep -q "INITIAL_LOG_MARKER" "$DATA_DIR/info.log" && pass "log preserved across stop" || fail "log lost by stop"
decoys_alive "after stop"

# --- 2. idempotent stop with no service running ---
bash "$MAIN" stop >/dev/null 2>&1
[ $? -eq 0 ] && pass "idempotent stop exit 0" || fail "idempotent stop failed"
decoys_alive "idempotent stop"

# --- 3. orphan fallback when app.pid is missing ---
bash "$MAIN" start >/dev/null 2>&1
ORPHAN_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$ORPHAN_PID" ] && SERVICE_PIDS="$SERVICE_PIDS $ORPHAN_PID"
rm -f "$DATA_DIR/app.pid"
bash "$MAIN" stop >/dev/null 2>&1
sleep 0.3
if [ -n "$ORPHAN_PID" ] && kill -0 "$ORPHAN_PID" 2>/dev/null; then
    fail "orphan service PID $ORPHAN_PID still alive after stop"
else
    pass "orphan service stopped without pidfile"
fi
decoys_alive "orphan stop"

# --- 4. upgrade_init stops service and backs up config ---
bash "$MAIN" start >/dev/null 2>&1
UP_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$UP_PID" ] && SERVICE_PIDS="$SERVICE_PIDS $UP_PID"
cp "$DATA_DIR/config.json" "$TMPROOT/config.before_upgrade"
bash "$UPGRADE_INIT" >/dev/null 2>&1
[ $? -eq 0 ] && pass "upgrade_init exit 0" || fail "upgrade_init failed"
sleep 0.3
if [ -n "$UP_PID" ] && kill -0 "$UP_PID" 2>/dev/null; then
    fail "upgrade_init left service PID $UP_PID alive"
else
    pass "upgrade_init stopped service"
fi
cmp -s "$TMPROOT/config.before_upgrade" "$DATA_DIR/config.json" && pass "upgrade_init kept config.json" || fail "upgrade_init changed config.json"
cmp -s "$TMPROOT/config.before_upgrade" "$DATA_DIR/config.json.bak" && pass "upgrade_init wrote config.json.bak" || fail "upgrade_init backup mismatch"
grep -q "INITIAL_LOG_MARKER" "$DATA_DIR/info.log" && pass "upgrade_init kept log" || fail "upgrade_init lost log"
decoys_alive "upgrade_init"

# --- 5. uninstall_init stops service, preserves @appdata ---
bash "$MAIN" start >/dev/null 2>&1
UN_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$UN_PID" ] && SERVICE_PIDS="$SERVICE_PIDS $UN_PID"
bash "$UNINSTALL_INIT" >/dev/null 2>&1
[ $? -eq 0 ] && pass "uninstall_init exit 0" || fail "uninstall_init failed"
sleep 0.3
if [ -n "$UN_PID" ] && kill -0 "$UN_PID" 2>/dev/null; then
    fail "uninstall_init left service PID $UN_PID alive"
else
    pass "uninstall_init stopped service"
fi
[ -s "$DATA_DIR/config.json" ] && pass "uninstall_init preserved @appdata config.json" || fail "uninstall_init deleted config"
grep -q "INITIAL_LOG_MARKER" "$DATA_DIR/info.log" && pass "uninstall_init preserved log" || fail "uninstall_init deleted log"
decoys_alive "uninstall_init"

# --- 6. shebang script service match via interpreter argv[1] ---
TARGET2="$TMPROOT/target2"
VAR2="$TMPROOT/var2"
mkdir -p "$TARGET2" "$VAR2"
printf '#!/bin/bash\nsleep 120\n' > "$TARGET2/guangyapan-rs"
chmod +x "$TARGET2/guangyapan-rs"
TRIM_APPDEST="$TARGET2" TRIM_PKGVAR="$VAR2" "$TARGET2/guangyapan-rs" >/dev/null 2>&1 &
SCRIPT_PID=$!
SERVICE_PIDS="$SERVICE_PIDS $SCRIPT_PID"
sleep 0.3
TRIM_APPDEST="$TARGET2" TRIM_PKGVAR="$VAR2" bash "$MAIN" stop >/dev/null 2>&1
sleep 0.3
if [ -n "$SCRIPT_PID" ] && kill -0 "$SCRIPT_PID" 2>/dev/null; then
    fail "script service PID $SCRIPT_PID still alive after stop"
else
    pass "shebang script service stopped via argv[1] match"
fi
decoys_alive "script service stop"

if [ "$FAILURES" -ne 0 ]; then
    echo "RESULT: FAIL ($FAILURES failures)"
    exit 1
fi
echo "RESULT: PASS"
exit 0
