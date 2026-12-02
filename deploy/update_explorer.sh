#!/usr/bin/env bash
# Updates a block explorer set up with install_explorer.sh: fetches the
# newest source, rebuilds, and restarts every explorer service on this
# server.
#
# Run as root:   bash /opt/cvn_explorer/deploy/update_explorer.sh
#
# The index is kept. If a network was started again (as devnet sometimes
# is), or a release says the index must be built again, name the network and
# its index is deleted first; the explorer then reads the chain from its
# node again:
#
#   bash /opt/cvn_explorer/deploy/update_explorer.sh devnet
#
# To move to one particular release and not the newest source, name its tag:
#
#   CVN_EXPLORER_VERSION=v0.1.0 bash /opt/cvn_explorer/deploy/update_explorer.sh
#
# If the build fails, nothing is stopped: the explorer that is running goes
# on running the program it has.
set -euo pipefail

# The whole of this file is read before any of it runs: the step that
# fetches the source may replace this very file while it is running.
main() {
DIR=/opt/cvn_explorer
TOOLS=/opt/cvn_explorer_rust
if [ "$(id -u)" -ne 0 ]; then
  echo "Run this as root (or with sudo)."; exit 1
fi

# Every name is checked before anything is fetched, built or stopped.
for network in "$@"; do
  case "$network" in
    cvn_testnet|devnet) ;;
    *) echo "Not changing anything: '$network' is not a network this script knows (cvn_testnet or devnet)."; exit 1 ;;
  esac
done
if [ ! -d "$DIR/.git" ] || [ ! -x "$DIR/cvn_explorer" ]; then
  echo "No explorer is installed in $DIR. Run install_explorer.sh first."; exit 1
fi

# One update at a time. The lock is let go when this script ends, however
# it ends.
if command -v flock >/dev/null 2>&1; then
  exec 9>/run/cvn_update_explorer.lock
  if ! flock -n 9; then
    echo "Another update is running on this server. Not changing anything."; exit 1
  fi
fi

echo "== Getting the source"
BEFORE="$(git -C "$DIR" rev-parse --short=12 HEAD)"
git -C "$DIR" fetch --tags --quiet origin
if [ -n "${CVN_EXPLORER_VERSION:-}" ]; then
  git -C "$DIR" checkout --quiet "refs/tags/$CVN_EXPLORER_VERSION"
  echo "   Building release $CVN_EXPLORER_VERSION"
else
  git -C "$DIR" checkout --quiet main
  git -C "$DIR" pull --ff-only
fi
AFTER="$(git -C "$DIR" rev-parse --short=12 HEAD)"
echo "   Source was at $BEFORE and is now at $AFTER"

echo "== Building"
# Built beside the program that is running, and moved into place only once
# the build has succeeded.
export RUSTUP_HOME="$TOOLS/rustup" CARGO_HOME="$TOOLS/cargo"
# Ubuntu's rustup is asked only to fetch Rust. It is told not to look for a
# newer version of itself: it was installed by apt, not into this folder,
# and stops with an error when it looks for itself here. The programs it
# fetched are then used directly, from where it put them.
rustup toolchain install stable --profile minimal --no-self-update || true
RUST_BIN=""
for candidate in "$RUSTUP_HOME"/toolchains/stable-*/bin; do
  if [ -x "$candidate/cargo" ] && [ -x "$candidate/rustc" ]; then
    RUST_BIN="$candidate"
  fi
done
if [ -z "$RUST_BIN" ]; then
  echo "Rust could not be fetched: no cargo and rustc were found under $RUSTUP_HOME/toolchains."
  echo "The lines above say what rustup reported."; exit 1
fi
(cd "$DIR" && PATH="$RUST_BIN:$PATH" cargo build --release --locked)
install -o root -g root -m 755 "$DIR/target/release/cvn_explorer" "$DIR/cvn_explorer.new"
mv -f "$DIR/cvn_explorer.new" "$DIR/cvn_explorer"

UNITS="$(systemctl list-unit-files --no-legend 'cvn-explorer-*.service' 2>/dev/null | awk '{print $1}')"
if [ -z "$UNITS" ]; then
  echo "The program is rebuilt, but no explorer service was found on this server to restart."; exit 1
fi

for network in "$@"; do
  UNIT="cvn-explorer-$network.service"
  DATA="/var/lib/cvn_explorer/$network"
  if ! echo "$UNITS" | grep -qx "$UNIT"; then
    echo "== No $network explorer is installed here; nothing of it is deleted"
    continue
  fi
  echo "== Deleting the $network index, to be built again from the node's blocks"
  systemctl stop "$UNIT"
  if [ -L "$DATA" ]; then
    echo "$DATA is a link to somewhere else. Nothing is deleted through it. Look at it first."; exit 1
  fi
  rm -f "$DATA/explorer_$network.db" "$DATA/explorer_$network.db-wal" "$DATA/explorer_$network.db-shm"
done

echo "== Restarting"
FAILED=""
for UNIT in $UNITS; do
  systemctl restart "$UNIT"
done
sleep 5
for UNIT in $UNITS; do
  if systemctl is-active --quiet "$UNIT"; then
    echo "   $UNIT is running"
  else
    echo "   $UNIT is NOT running. To see why:  journalctl -u $UNIT -n 40"
    FAILED=yes
  fi
done
echo
if [ -n "$FAILED" ]; then
  echo "The program was updated, but not every explorer started again."; exit 1
fi
echo "Done. Every explorer on this server runs the program built from $AFTER."
echo "  Whether each is in step with its node:"
echo "    curl http://127.0.0.1:8088/api/status     (the CVN Testnet)"
echo "    curl http://127.0.0.1:8089/api/status     (devnet)"
}
main "$@"; exit
