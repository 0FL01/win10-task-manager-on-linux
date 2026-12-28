#!/usr/bin/env bash
# Strict, actual-kernel dual-family parity gate. Run on a disposable hosted VM,
# never on a production desktop. Only the ephemeral network namespace needs root.
set -Eeuo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
uid=$(id -u)
gid=$(id -g)
if [[ $uid == 0 ]]; then
    echo 'Start the sock_diag verifier as the ordinary CI user, not root.' >&2
    exit 2
fi
parent_net=$(readlink /proc/self/ns/net)
messages=$(mktemp)
receipt=$(mktemp)
trap 'rm -f -- "$messages" "$receipt"' EXIT
# Build outside the disconnected netns; never let Cargo run as root.
cargo test --locked -p mc-magpie --lib --no-run --message-format=json > "$messages"
binary=$(python3 - "$messages" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as messages:
    executables = {
        item["executable"]
        for item in map(json.loads, messages)
        if item.get("reason") == "compiler-artifact"
        and item.get("target", {}).get("name") == "mc_magpie"
        and item.get("profile", {}).get("test")
        and item.get("executable")
    }
if len(executables) != 1:
    raise SystemExit("expected precisely one mc-magpie lib test executable")
print(executables.pop())
PY
)
test -x "$binary"
# A mistyped libtest filter otherwise succeeds after running zero tests.
"$binary" --list | grep -Fx 'sockets::tests::compat_live_dual_family_socket_parity: test' >/dev/null
# The addresses stay in this unnamed netns, with no link or route to the runner
# or Internet. Distinct local source/destination endpoints intentionally test
# non-loopback address classification, independent of physical routing.
sudo -n timeout --signal=TERM --kill-after=5s 45s unshare --net --fork --kill-child=SIGKILL -- bash -ceu '
    uid=$1
    gid=$2
    binary=$3
    parent_net=$4
    test "$(readlink /proc/self/ns/net)" != "$parent_net"
    ip link set lo up
    ip -4 address add 192.0.2.1/32 dev lo
    ip -4 address add 192.0.2.2/32 dev lo
    ip -6 address add fd00:746d::1/128 dev lo nodad
    ip -6 address add fd00:746d::2/128 dev lo nodad
    test -z "$(ip -4 route show default)"
    test -z "$(ip -6 route show default)"
    exec setpriv --reuid "$uid" --regid "$gid" --clear-groups \
        --bounding-set=-all --inh-caps=-all --ambient-caps=-all --no-new-privs \
        env -i PATH=/usr/bin:/bin RUST_BACKTRACE=1 \
        TM_REQUIRE_SOCK_DIAG_IPV6=1 TM_REQUIRE_SOCK_DIAG_NONLOOPBACK=1 \
        "$binary" sockets::tests::compat_live_dual_family_socket_parity \
        --exact --nocapture --test-threads=1
' _ "$uid" "$gid" "$binary" "$parent_net" 2>&1 | tee "$receipt"
# Require the terminal marker after all five held fixtures, both samplers and
# closed-state checks. A skipped/zero-test run can never qualify this route.
grep -F 'qualified native IPv4/IPv6 and mapped proxy loopback plus ordinary IPv4/IPv6: 114688 exact per-PID bytes, no fallback' "$receipt" >/dev/null
