#!/bin/bash
# Independent B12 lifecycle behavior checks for the Rust cmd scripts.
# Runs against a staged copy (usually extracted from the packaged FPK) with
# TRIM_APPDEST/TRIM_PKGVAR isolation. Never touches the real NAS or port 8999
# service; exits 77 when the host cannot run the checks (no /proc, busy port,
# missing python/sleep helper).
#
# Usage: bash lifecycle_behavior.sh <cmd_dir> [python_bin]

set -u

CMD_DIR="${1:-}"
PYTHON_BIN="${2:-${PYTHON_BIN:-}}"
if [ -z "$CMD_DIR" ] || [ ! -d "$CMD_DIR" ]; then
    echo "SKIP: cmd_dir missing"
    exit 77
fi
if [ -z "$PYTHON_BIN" ]; then
    PYTHON_BIN=$(command -v python 2>/dev/null || command -v python3 2>/dev/null || true)
fi
if [ -z "$PYTHON_BIN" ] || ! "$PYTHON_BIN" -c 'import socket' >/dev/null 2>&1; then
    echo "SKIP: usable python interpreter unavailable for mock listener"
    exit 77
fi
if [ ! -d /proc ] || [ ! -r "/proc/$$/cmdline" ]; then
    echo "SKIP: procfs unavailable"
    exit 77
fi
if (exec 3<>/dev/tcp/127.0.0.1/8999) >/dev/null 2>&1; then
    echo "SKIP: port 8999 already occupied"
    exit 77
fi

MAIN="$CMD_DIR/main"
UPGRADE_INIT="$CMD_DIR/upgrade_init"
UNINSTALL_INIT="$CMD_DIR/uninstall_init"
for f in "$MAIN" "$UPGRADE_INIT" "$UNINSTALL_INIT"; do
    [ -f "$f" ] || { echo "SKIP: missing staged script $f"; exit 77; }
done

TMPROOT=$(mktemp -d "${TMPDIR:-/tmp}/gyp_b12_lifecycle.XXXXXX") || exit 1
TARGET_DIR="$TMPROOT/target"
TARGET_EXE="$TMPROOT/target-exe"
DATA_DIR="$TMPROOT/var"
DECOY_DIR="$TMPROOT/decoy"
mkdir -p "$TARGET_DIR" "$TARGET_EXE" "$DATA_DIR" "$DECOY_DIR"
SERVICE_BIN="$TARGET_DIR/guangyapan-rs"
SLEEP_BIN=$(command -v sleep 2>/dev/null || true)
PERL_BIN=$(command -v perl 2>/dev/null || true)
SLEEPER_PID=""

# Start a real (non-script) executable at $dest that sleeps for 120s.
# On Ubuntu 26.04, coreutils sleep is a uutils multi-call binary/hardlink: a
# renamed copy cannot dispatch its applet (uutils trusts the kernel exec path),
# even with exec -a. Probe the copy and fall back to a copied perl binary
# (in-process sleep, no applet dispatch).
start_real_sleeper() {
    local dest="$1"
    SLEEPER_PID=""
    if [ -n "$SLEEP_BIN" ]; then
        cp "$SLEEP_BIN" "$dest"
        chmod +x "$dest"
        if "$dest" 0 >/dev/null 2>&1; then
            "$dest" 120 >/dev/null 2>&1 &
            SLEEPER_PID=$!
            return 0
        fi
    fi
    if [ -n "$PERL_BIN" ]; then
        cp "$PERL_BIN" "$dest"
        chmod +x "$dest"
        if "$dest" -e '1' >/dev/null 2>&1; then
            "$dest" -e 'sleep 120' >/dev/null 2>&1 &
            SLEEPER_PID=$!
            return 0
        fi
    fi
    return 1
}

FAILURES=0
PASSES=0
pass() { echo "PASS: $*"; PASSES=$((PASSES + 1)); }
fail() { echo "FAIL: $*"; FAILURES=$((FAILURES + 1)); }
check_alive() {
    local label="$1" pid="$2"
    if kill -0 "$pid" 2>/dev/null; then
        pass "$label: pid $pid alive"
        return 0
    fi
    fail "$label: pid $pid not alive"
    return 1
}
check_dead() {
    local label="$1" pid="$2"
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
        fail "$label: pid $pid still alive"
        return 1
    fi
    pass "$label: pid $pid gone"
    return 0
}

DECOY_PIDS=""
SERVICE_PIDS=""
cleanup() {
    local pid pidfile_pid=""
    for pid in $DECOY_PIDS $SERVICE_PIDS; do
        kill -9 "$pid" 2>/dev/null || true
    done
    if [ -f "$DATA_DIR/app.pid" ]; then
        pidfile_pid=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
        [ -n "$pidfile_pid" ] && kill -9 "$pidfile_pid" 2>/dev/null || true
    fi
    sleep 0.2
    rm -rf "$TMPROOT" 2>/dev/null || true
}
trap cleanup EXIT

export PYTHON_BIN
export TRIM_APPDEST="$TARGET_DIR"
export TRIM_PKGVAR="$DATA_DIR"

# Mock service: bash shebang wrapper (exercises argv[1] interpreter matching)
# that keeps a real TCP listener on PORT so cmd/main start/status can work.
cat > "$SERVICE_BIN" <<'SVC'
#!/bin/bash
"$PYTHON_BIN" -c '
import os, signal, socket, sys, time
port = int(os.environ.get("PORT", "8999"))
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", port))
s.listen(5)
def bye(*_a):
    try:
        s.close()
    except Exception:
        pass
    sys.exit(0)
signal.signal(signal.SIGTERM, bye)
signal.signal(signal.SIGINT, bye)
while True:
    try:
        c, _ = s.accept()
        c.close()
    except Exception:
        time.sleep(0.05)
' &
child=$!
trap 'kill -TERM "$child" 2>/dev/null; wait "$child" 2>/dev/null; exit 0' TERM INT
wait "$child"
SVC
chmod +x "$SERVICE_BIN"

printf '{"access_token":"KEEP_ME_TOKEN","download_dir":"/tmp/keep"}\n' > "$DATA_DIR/config.json"
printf 'INITIAL_LOG_MARKER_B12\n' > "$DATA_DIR/info.log"

# --- decoys that must never be killed by stop/upgrade/uninstall ---
# 1. verifier-like python process: service path appears only in a later argument.
MSYS2_ARG_CONV_EXCL='*' "$PYTHON_BIN" -c 'import time; time.sleep(120)' \
    --binary "$SERVICE_BIN" dummy >/dev/null 2>&1 &
DECOY_VERIFIER=$!
# 2. same basename "guangyapan-rs" in another directory, real executable.
if start_real_sleeper "$DECOY_DIR/guangyapan-rs"; then
    DECOY_SAMENAME=$SLEEPER_PID
else
    printf '#!/bin/bash\nsleep 120\n' > "$DECOY_DIR/guangyapan-rs"
    chmod +x "$DECOY_DIR/guangyapan-rs"
    "$DECOY_DIR/guangyapan-rs" >/dev/null 2>&1 &
    DECOY_SAMENAME=$!
fi
# 3. spoofed argv[0] equal to the service path (executable is not the service).
#    Use perl when available: it ignores argv[0] and does not exit early, while
#    uutils sleep would resolve the applet from argv[0]/exec path.
if [ -n "$PERL_BIN" ]; then
    bash -c 'exec -a "$1" "$2" -e "sleep 120"' \
        _ "$SERVICE_BIN" "$PERL_BIN" >/dev/null 2>&1 &
else
    bash -c 'exec -a "$1" sleep 120' _ "$SERVICE_BIN" >/dev/null 2>&1 &
fi
DECOY_ARGV0=$!
# 4. unrelated python process carrying no matching legacy path.
MSYS2_ARG_CONV_EXCL='*' "$PYTHON_BIN" -c 'import time; time.sleep(120)' unrelated \
    dummy >/dev/null 2>&1 &
DECOY_PYTHON=$!
DECOY_PIDS="$DECOY_VERIFIER $DECOY_SAMENAME $DECOY_ARGV0 $DECOY_PYTHON"
sleep 0.5

decoys_alive() {
    local label="$1" pid ok=1
    for pid in $DECOY_PIDS; do
        if ! kill -0 "$pid" 2>/dev/null; then
            fail "$label: decoy pid $pid was killed"
            ok=0
        fi
    done
    if [ "$ok" -eq 1 ]; then
        pass "$label: all 4 decoys survived"
    fi
}
decoys_alive "setup"

# --- A. real start -> status -> stop flow ---
bash "$MAIN" start >"$TMPROOT/start.out" 2>&1
if [ $? -eq 0 ] && grep -q "启动成功" "$TMPROOT/start.out"; then
    pass "main start exit 0 and reports success"
else
    fail "main start failed: $(cat "$TMPROOT/start.out" 2>/dev/null)"
fi
SERVICE_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
if [ -n "$SERVICE_PID" ] && kill -0 "$SERVICE_PID" 2>/dev/null; then
    SERVICE_PIDS="$SERVICE_PIDS $SERVICE_PID"
    pass "pidfile recorded live service pid $SERVICE_PID"
else
    fail "pidfile missing/dead: '$SERVICE_PID'"
fi
bash "$MAIN" status >/dev/null 2>&1
[ $? -eq 0 ] && pass "status rc=0 while running" || fail "status did not return 0"
cp "$DATA_DIR/config.json" "$TMPROOT/config.before"
bash "$MAIN" stop >"$TMPROOT/stop.out" 2>&1
[ $? -eq 0 ] && pass "main stop exit 0" || fail "main stop exit non-zero"
sleep 0.4
check_dead "real mock service after stop" "$SERVICE_PID"
if [ -e "$DATA_DIR/app.pid" ]; then
    fail "app.pid still present after stop"
else
    pass "app.pid removed after stop"
fi
bash "$MAIN" status >/dev/null 2>&1
[ $? -eq 3 ] && pass "status rc=3 after stop" || fail "status did not return 3 after stop"
cmp -s "$TMPROOT/config.before" "$DATA_DIR/config.json" \
    && pass "config.json preserved across stop" || fail "config.json changed by stop"
grep -q "INITIAL_LOG_MARKER_B12" "$DATA_DIR/info.log" \
    && pass "info.log preserved across stop" || fail "info.log lost by stop"
decoys_alive "after stop"
if (exec 3<>/dev/tcp/127.0.0.1/8999) >/dev/null 2>&1; then
    fail "port 8999 still listening after stop"
else
    pass "port 8999 released after stop"
fi

# --- B. idempotent stop with nothing running ---
bash "$MAIN" stop >/dev/null 2>&1
[ $? -eq 0 ] && pass "idempotent stop exit 0" || fail "idempotent stop failed"
[ -e "$DATA_DIR/app.pid" ] && fail "idempotent stop left app.pid" || pass "no residual app.pid"
decoys_alive "idempotent stop"

# --- C. restart replaces process cleanly ---
bash "$MAIN" start >/dev/null 2>&1
P1=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$P1" ] && SERVICE_PIDS="$SERVICE_PIDS $P1"
bash "$MAIN" restart >/dev/null 2>&1
RESTART_RC=$?
[ "$RESTART_RC" -eq 0 ] && pass "restart exit 0" || fail "restart failed rc=$RESTART_RC"
sleep 0.4
P2=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$P2" ] && SERVICE_PIDS="$SERVICE_PIDS $P2"
if [ -n "$P2" ] && [ "$P2" != "$P1" ] && kill -0 "$P2" 2>/dev/null; then
    pass "restart started new service pid $P2"
else
    fail "restart did not start a new live pid (old=$P1 new=$P2)"
fi
check_dead "old service after restart" "$P1"
decoys_alive "restart"
bash "$MAIN" stop >/dev/null 2>&1
sleep 0.3
check_dead "new service after stop" "$P2"
[ -e "$DATA_DIR/app.pid" ] && fail "restart stop left pidfile" || pass "restart stop left no pidfile"
decoys_alive "restart stop"

# --- D. orphan fallback: pidfile removed while service is alive ---
bash "$MAIN" start >/dev/null 2>&1
ORPHAN_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$ORPHAN_PID" ] && SERVICE_PIDS="$SERVICE_PIDS $ORPHAN_PID"
rm -f "$DATA_DIR/app.pid"
bash "$MAIN" stop >/dev/null 2>&1
sleep 0.4
check_dead "orphan service without pidfile" "$ORPHAN_PID"
decoys_alive "orphan stop"

# --- E. /proc/<pid>/exe exact match with a real executable (not a script) ---
if start_real_sleeper "$TARGET_EXE/guangyapan-rs"; then
    EXE_PID=$SLEEPER_PID
    SERVICE_PIDS="$SERVICE_PIDS $EXE_PID"
    sleep 0.3
    EXE_READLINK=$(readlink "/proc/$EXE_PID/exe" 2>/dev/null || true)
    [ "$EXE_READLINK" = "$TARGET_EXE/guangyapan-rs" ] \
        && pass "direct exec /proc/exe equals service path" \
        || fail "direct exec /proc/exe mismatch: $EXE_READLINK"
    # no pidfile: must be found by /proc scan exact exe match only.
    TRIM_APPDEST="$TARGET_EXE" TRIM_PKGVAR="$DATA_DIR" bash "$MAIN" stop >/dev/null 2>&1
    sleep 0.4
    check_dead "direct exe service without pidfile" "$EXE_PID"
    decoys_alive "direct exe stop"
else
    pass "direct executable subtest skipped (sleep helper missing)"
fi
export TRIM_APPDEST="$TARGET_DIR"

# --- F. legacy python guangyapan/main.py processes are left untouched ---
MSYS2_ARG_CONV_EXCL='*' "$PYTHON_BIN" -c 'import time; time.sleep(120)' \
    "$TARGET_DIR/main.py" dummy >/dev/null 2>&1 &
LEGACY_TARGET=$!
MSYS2_ARG_CONV_EXCL='*' "$PYTHON_BIN" -c 'import time; time.sleep(120)' \
    "$TMPROOT/es/@appdata/guangyapan/main.py" dummy >/dev/null 2>&1 &
LEGACY_APPDATA=$!
SERVICE_PIDS="$SERVICE_PIDS $LEGACY_TARGET $LEGACY_APPDATA"
sleep 0.4
if kill -0 "$LEGACY_TARGET" 2>/dev/null && kill -0 "$LEGACY_APPDATA" 2>/dev/null; then
    pass "legacy python decoys started"
else
    fail "legacy python decoys failed to start"
fi
bash "$MAIN" stop >/dev/null 2>&1
sleep 0.5
check_alive "legacy TARGET/main.py python process preserved" "$LEGACY_TARGET"
check_alive "legacy @appdata/guangyapan/main.py python process preserved" "$LEGACY_APPDATA"
decoys_alive "legacy python untouched"

# --- G. upgrade_init: backup config, stop real service, idempotent ---
bash "$MAIN" start >/dev/null 2>&1
UP_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$UP_PID" ] && SERVICE_PIDS="$SERVICE_PIDS $UP_PID"
cp "$DATA_DIR/config.json" "$TMPROOT/config.pre_upgrade"
bash "$UPGRADE_INIT" >/dev/null 2>&1
[ $? -eq 0 ] && pass "upgrade_init exit 0" || fail "upgrade_init exit non-zero"
sleep 0.4
check_dead "service after upgrade_init" "$UP_PID"
cmp -s "$TMPROOT/config.pre_upgrade" "$DATA_DIR/config.json" \
    && pass "upgrade_init preserved config.json" || fail "upgrade_init changed config.json"
cmp -s "$TMPROOT/config.pre_upgrade" "$DATA_DIR/config.json.bak" \
    && pass "upgrade_init wrote config.json.bak" || fail "upgrade_init backup mismatch"
grep -q "INITIAL_LOG_MARKER_B12" "$DATA_DIR/info.log" \
    && pass "upgrade_init preserved info.log" || fail "upgrade_init lost info.log"
decoys_alive "upgrade_init"
bash "$UPGRADE_INIT" >/dev/null 2>&1
[ $? -eq 0 ] && pass "upgrade_init idempotent exit 0" || fail "upgrade_init idempotent failed"
decoys_alive "upgrade_init idempotent"

# --- H. uninstall_init: stop real service, preserve @appdata, idempotent ---
bash "$MAIN" start >/dev/null 2>&1
UN_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
[ -n "$UN_PID" ] && SERVICE_PIDS="$SERVICE_PIDS $UN_PID"
MSYS2_ARG_CONV_EXCL='*' "$PYTHON_BIN" -c 'import time; time.sleep(120)' \
    "$TMPROOT/es2/@appdata/guangyapan/main.py" dummy >/dev/null 2>&1 &
UN_LEGACY=$!
SERVICE_PIDS="$SERVICE_PIDS $UN_LEGACY"
bash "$UNINSTALL_INIT" >/dev/null 2>&1
[ $? -eq 0 ] && pass "uninstall_init exit 0" || fail "uninstall_init exit non-zero"
sleep 0.5
check_dead "service after uninstall_init" "$UN_PID"
check_alive "legacy python after uninstall_init" "$UN_LEGACY"
[ -s "$DATA_DIR/config.json" ] && pass "uninstall_init preserved config.json" || fail "uninstall_init deleted config.json"
grep -q "INITIAL_LOG_MARKER_B12" "$DATA_DIR/info.log" \
    && pass "uninstall_init preserved info.log" || fail "uninstall_init deleted info.log"
[ -d "$DATA_DIR" ] && pass "uninstall_init preserved @appdata directory" || fail "uninstall_init removed @appdata"
decoys_alive "uninstall_init"
bash "$UNINSTALL_INIT" >/dev/null 2>&1
[ $? -eq 0 ] && pass "uninstall_init idempotent exit 0" || fail "uninstall_init idempotent failed"
decoys_alive "uninstall_init idempotent"

# --- I. final no-residual check ---
if [ -e "$DATA_DIR/app.pid" ]; then
    FINAL_PID=$(cat "$DATA_DIR/app.pid" 2>/dev/null || true)
    if [ -n "$FINAL_PID" ] && kill -0 "$FINAL_PID" 2>/dev/null; then
        fail "final app.pid still references live pid $FINAL_PID"
    else
        pass "final app.pid is stale dead pid (preserved @appdata, no live residual)"
    fi
else
    pass "final no app.pid residual"
fi
if (exec 3<>/dev/tcp/127.0.0.1/8999) >/dev/null 2>&1; then
    fail "final port 8999 residual listener"
else
    pass "final no port 8999 listener"
fi
decoys_alive "final"

echo "TOTAL_PASS=$PASSES"
echo "TOTAL_FAIL=$FAILURES"
if [ "$FAILURES" -ne 0 ]; then
    echo "RESULT: FAIL"
    exit 1
fi
echo "RESULT: PASS"
exit 0
