#!/usr/bin/env bash
# Sets up the Covenant Standard block explorer on an Ubuntu server, as a
# service that starts by itself when the server boots and restarts if it
# stops.
#
# The explorer reads blocks from a CVN node and keeps its own index. It
# should have a node of its own on this same server, set up first with
# deploy/install_seed.sh from the node's repository,
# https://github.com/kalashnikovski/cvn_rust (the Rust program; its service
# is cvn-seed-NETWORK-rust). That node need not be one of the network's
# listed seeds, and should not be: a seed does one job.
#
# Run as root, once for each network the server should show:
#
#   bash install_explorer.sh                 the CVN Testnet, from the node
#                                            on this server
#   bash install_explorer.sh cvn_testnet     the same, by name
#   bash install_explorer.sh devnet          the development network
#   bash install_explorer.sh devnet https://NAME/
#                                            reading from a node somewhere
#                                            else, for a trial
#
# A development network whose nodes were started with shortened sweep or
# vault periods needs the same figures here, or the explorer stops at the
# first block where the counts part:
#
#   CVN_DEVNET_SWEEP_BLOCKS=30 CVN_DEVNET_VAULT_BLOCKS=100 bash install_explorer.sh devnet
#
# To build one particular release and not the newest source, name its tag:
#
#   CVN_EXPLORER_VERSION=v0.1.0 bash install_explorer.sh cvn_testnet
#
# The explorer runs as a user of its own, cvn-explorer, keeps its index in
# /var/lib/cvn_explorer/NETWORK, and answers only on this machine
# (127.0.0.1). To put it on the internet under a name, with HTTPS, run
# install_https.sh afterwards.
#
# Running it again for the same network is safe: it updates and restarts.
# The index is kept. It can also be deleted at any time; the explorer builds
# it again from the node's blocks.
set -euo pipefail

# The whole of this file is read before any of it runs: the step that
# fetches the source may replace this very file while it is running.
main() {
NETWORK="${1:-cvn_testnet}"
NODE="${2:-}"
DIR=/opt/cvn_explorer               # the program and its source: root's
TOOLS=/opt/cvn_explorer_rust        # the Rust it is built with: root's
RUN_USER=cvn-explorer               # the user the explorer runs as
DATA="/var/lib/cvn_explorer/$NETWORK"   # the index
REPO="${CVN_EXPLORER_REPO:-https://github.com/kalashnikovski/cvn_explorer}"

case "$NETWORK" in
  cvn_testnet) NODE_PORT=18081; LISTEN_PORT=8088 ;;
  devnet)      NODE_PORT=28081; LISTEN_PORT=8089 ;;
  *) echo "Unknown network: $NETWORK (use cvn_testnet or devnet)"; exit 1 ;;
esac
if [ -z "$NODE" ]; then
  NODE="http://127.0.0.1:$NODE_PORT"
fi
# The node's address ends up in a service file written by root: nothing but
# the characters of a web address is let through.
case "$NODE" in
  *[!A-Za-z0-9.:/_-]*) echo "Give the node's address alone, for example http://127.0.0.1:$NODE_PORT"; exit 1 ;;
esac
case "$NODE" in
  http://?*|https://?*) ;;
  *) echo "The node's address must start with http:// or https://. Got: $NODE"; exit 1 ;;
esac
NODE="${NODE%/}"
EXTRA=""
for setting in SWEEP VAULT; do
  name="CVN_DEVNET_${setting}_BLOCKS"
  value="${!name:-}"
  if [ -n "$value" ]; then
    if [ "$NETWORK" != devnet ]; then
      echo "$name can only be given for devnet."; exit 1
    fi
    case "$value" in
      ''|*[!0-9]*|0*) echo "$name must be a whole number, 1 or more. Got: $value"; exit 1 ;;
    esac
    case "$setting" in
      SWEEP) EXTRA="$EXTRA --sweep-blocks $value" ;;
      VAULT) EXTRA="$EXTRA --vault-blocks $value" ;;
    esac
  fi
done
if [ "$(id -u)" -ne 0 ]; then
  echo "Run this as root (or with sudo)."; exit 1
fi

echo "== Checking that the node answers at $NODE"
export DEBIAN_FRONTEND=noninteractive
apt-get update -y
apt-get install -y git curl build-essential
if ! curl -s --max-time 15 "$NODE/tip" | grep -q current_height; then
  echo "No node answered at $NODE/tip."
  if [ "$NODE" = "http://127.0.0.1:$NODE_PORT" ]; then
    echo "Set a $NETWORK node up on this server first, with deploy/install_seed.sh from"
    echo "https://github.com/kalashnikovski/cvn_rust (deploy/README.md there says how),"
    echo "and run this again."
  fi
  exit 1
fi

echo "== Installing Rust, which the explorer is built with"
# Ubuntu's own Rust is older than the explorer needs. Its rustup package
# fetches the current one from the Rust project, into a folder of its own
# that only this script uses.
if ! command -v rustup >/dev/null 2>&1; then
  if ! apt-get install -y rustup; then
    echo "This system has no rustup package. Use Ubuntu 24.04 or newer, or install rustup"
    echo "from https://rustup.rs as root and run this again."; exit 1
  fi
fi
export RUSTUP_HOME="$TOOLS/rustup" CARGO_HOME="$TOOLS/cargo"
install -d -o root -g root -m 755 "$TOOLS"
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
echo "   $("$RUST_BIN/cargo" --version)"

echo "== Getting the source"
if [ ! -d "$DIR/.git" ]; then
  git clone "$REPO" "$DIR"
fi
git -C "$DIR" fetch --tags --quiet origin
if [ -n "${CVN_EXPLORER_VERSION:-}" ]; then
  git -C "$DIR" checkout --quiet "refs/tags/$CVN_EXPLORER_VERSION"
  echo "   Building release $CVN_EXPLORER_VERSION"
else
  git -C "$DIR" checkout --quiet main
  git -C "$DIR" pull --ff-only
fi

echo "== Building (a few minutes the first time)"
# --locked: exactly the versions of the libraries that the source names.
# The program is copied beside the old one and moved into place, so an
# explorer that is running keeps its own file until it is restarted. The
# source and the program stay root's: the explorer's user can run the
# program but never change it.
(cd "$DIR" && PATH="$RUST_BIN:$PATH" cargo build --release --locked)
install -o root -g root -m 755 "$DIR/target/release/cvn_explorer" "$DIR/cvn_explorer.new"
mv -f "$DIR/cvn_explorer.new" "$DIR/cvn_explorer"
chmod 755 "$DIR"

echo "== Making the explorer's user and folder"
# The explorer answers strangers, so it runs as a user of its own, with a
# folder of its own to write in. It cannot change the program.
if ! id -u "$RUN_USER" >/dev/null 2>&1; then
  useradd --system --user-group --home-dir /var/lib/cvn_explorer --shell /usr/sbin/nologin "$RUN_USER"
fi
# The folder that holds every network's folder is root's, so that the
# explorer of one network can never make or replace the folder of another.
# A folder that turns out to be a link to somewhere else is not what this
# script leaves, and nothing is done through it.
install -d -o root -g root -m 755 /var/lib/cvn_explorer
if [ -L "$DATA" ]; then
  echo "$DATA is a link to somewhere else. This script does not make it so. Look at it before running this again."; exit 1
fi
install -d -o "$RUN_USER" -g "$RUN_USER" -m 750 "$DATA"

echo "== Installing the service"
UNIT="cvn-explorer-$NETWORK"
UNIT_FILE="/etc/systemd/system/$UNIT.service"
cat > "$UNIT_FILE" <<EOF
[Unit]
Description=Covenant Standard (CVN) block explorer, $NETWORK
After=network-online.target cvn-seed-$NETWORK-rust.service cvn-seed-$NETWORK.service
Wants=network-online.target

[Service]
User=$RUN_USER
Group=$RUN_USER
WorkingDirectory=$DATA
ExecStart=$DIR/cvn_explorer --network $NETWORK --node $NODE --listen 127.0.0.1:$LISTEN_PORT --index $DATA/explorer_$NETWORK.db$EXTRA
Restart=always
RestartSec=10
# The explorer needs little; this stops a fault from taking the whole
# server down.
MemoryMax=600M
LimitNOFILE=65536
# The explorer answers strangers. It may write in its own folder and nowhere
# else, and can never become another user.
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=$DATA
ProtectHome=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectControlGroups=true
RestrictSUIDSGID=true

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable "$UNIT" >/dev/null
systemctl restart "$UNIT"

echo "== Waiting for it to read the chain"
# The first start reads every block from the node. That took under 20
# seconds for 9,500 blocks; a long chain takes longer, and the explorer says
# how far it has got meanwhile.
STATE=""
for _ in $(seq 1 90); do
  STATE="$(curl -s --max-time 5 "http://127.0.0.1:$LISTEN_PORT/api/status" || true)"
  if echo "$STATE" | grep -q '"in_step": true'; then
    break
  fi
  sleep 2
done
echo
systemctl --no-pager --lines=8 status "$UNIT" || true
echo
if echo "$STATE" | grep -q '"in_step": true'; then
  echo "Done. The explorer for $NETWORK is running, in step with its node, and will start by itself after a reboot."
else
  echo "The explorer for $NETWORK is installed and running, but it is not in step with its node yet. It says:"
  echo "$STATE"
  echo "If it is still catching up, give it time. Otherwise its log says why (see below)."
fi
echo "  It answers on this machine only:  http://127.0.0.1:$LISTEN_PORT/"
echo "  Put it on the internet:           bash $DIR/deploy/install_https.sh NAME $NETWORK"
echo "  See what it is doing:             journalctl -u $UNIT -f     (a line starting PROBLEM: is one to read)"
echo "  Whether it is in step:            curl http://127.0.0.1:$LISTEN_PORT/api/status"
echo "  Its index:                        $DATA (it runs as the user $RUN_USER, not as root)"
echo "  Stop it:                          systemctl stop $UNIT"
echo "  Update it later:                  bash $DIR/deploy/update_explorer.sh"
if ! echo "$STATE" | grep -q '"in_step": true'; then
  exit 1
fi
}
main "$@"; exit
