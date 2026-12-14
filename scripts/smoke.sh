#!/usr/bin/env bash
# End-to-end smoke test over real UDP on localhost: starts the release server on a temporary
# config, checks it answers a query, runs bots that chat, fight and rejoin, checks the server
# counts them mid-run, then stops it with SIGINT (Ctrl+C) and expects a clean shutdown.
# Server and protocol only: the bots run the mock game, never the real one.
#
#   cargo build --release -p vicemp-server -p vicemp-bot && scripts/smoke.sh
#
# BIN (default target/release) and PORT (default 7795) can be overridden. On Windows (Git Bash)
# SIGINT cannot reach a native process, so the last step is skipped there.
set -euo pipefail

BIN=${BIN:-target/release}
PORT=${PORT:-7795}
ADDR=127.0.0.1:$PORT
BOTS=8
dir=$(mktemp -d)
srv=
cleanup() {
    [ -n "$srv" ] && kill "$srv" 2>/dev/null || true
    rm -rf "$dir"
}
trap cleanup EXIT
fail() {
    echo "smoke: FAILED: $*" >&2
    echo "--- server log ---" >&2
    sed 's/\x1b\[[0-9;]*m//g' "$dir/server.log" >&2 || true
    exit 1
}

cat > "$dir/server.toml" <<EOF
[server]
name = "Smoke test"
bind = "$ADDR"
max_players = 16
[network]
max_players_per_address = 0
[game]
required_build = ""
EOF

# stdin from /dev/null: the console sees end of input and the server keeps running.
"$BIN/vicemp-server" --config "$dir/server.toml" < /dev/null 2> "$dir/server.log" &
srv=$!

for _ in $(seq 1 40); do
    "$BIN/vicemp-server" --query "$ADDR" > /dev/null 2>&1 && break
    kill -0 "$srv" 2>/dev/null || fail "server exited at start"
    sleep 0.25
done
"$BIN/vicemp-server" --query "$ADDR" | tee "$dir/query0.txt"
grep -q "players 0/16" "$dir/query0.txt" || fail "empty server does not report 0/16"

"$BIN/vicemp-bot" --server "$ADDR" --count $BOTS --seconds 15 --chat 2 --fight 1 --churn 4 --quiet > "$dir/bots.txt" &
bots=$!
sleep 8
"$BIN/vicemp-server" --query "$ADDR" | tee "$dir/query1.txt"
# A churning bot may be between leaving and joining again.
grep -Eq "players ($BOTS|$((BOTS - 1)))/16" "$dir/query1.txt" || fail "server does not report $BOTS players mid-run"
wait "$bots" || { cat "$dir/bots.txt"; fail "not every bot joined"; }
cat "$dir/bots.txt"
grep -q "summary: [0-9]* of [0-9]* bots joined" "$dir/bots.txt" || fail "no bot summary"

case "$(uname -s)" in
MINGW* | MSYS* | CYGWIN*)
    echo "smoke: SIGINT step skipped on Windows"
    ;;
*)
    kill -INT "$srv"
    code=0
    wait "$srv" || code=$?
    srv=
    [ "$code" -eq 0 ] || fail "server exited with $code after SIGINT"
    grep -q "shutting down" "$dir/server.log" || fail "no clean shutdown after SIGINT"
    ;;
esac
grep -qi "panicked" "$dir/server.log" && fail "the server panicked"
echo "smoke: OK"
