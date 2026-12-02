#!/usr/bin/env bash
# Gives the block explorer a name and HTTPS, so that it opens as
# https://NAME/ and a browser shows the padlock.
#
# It installs Caddy, a small web server that fetches a free certificate from
# Let's Encrypt and renews it by itself. Caddy listens on ports 80 and 443
# and passes each request to the explorer on this same machine. The explorer
# itself is not changed, and goes on answering only on this machine.
#
# Before running it, the name must already point at this server: an "A"
# record for it, holding this server's address, at whoever the domain was
# registered with. The script checks, and stops if it does not. If the name
# is behind Cloudflare with the orange cloud on, switch the cloud to grey
# until this script has finished, so that the certificate can be fetched.
#
# Run as root, after install_explorer.sh:
#
#   bash install_https.sh explorer.covenantstandard.online cvn_testnet
#   bash install_https.sh devnet-explorer.covenantstandard.online devnet
#
# Running it again is safe. Each network has a name of its own.
#
# It keeps its settings in a file of its own, /etc/caddy/cvn_explorer_NETWORK.caddy,
# and adds one line to /etc/caddy/Caddyfile that reads such files. Anything
# else already in that Caddyfile is left as it is. (The node's own
# install_https.sh writes the whole Caddyfile afresh. If that is ever run on
# this server afterwards, run this script again to put the line back.)
set -euo pipefail

NAME="${1:-}"
NETWORK="${2:-cvn_testnet}"

case "$NETWORK" in
  cvn_testnet) PORT=8088 ;;
  devnet)      PORT=8089 ;;
  *) echo "Unknown network: $NETWORK (use cvn_testnet or devnet)"; exit 1 ;;
esac
case "$NAME" in
  ''|*[!a-z0-9.-]*|*..*|.*|*.) echo "Give the name the explorer is to answer to, for example explorer.covenantstandard.online"; exit 1 ;;
esac
case "$NAME" in
  *.*) ;;
  *) echo "That is not a full name: $NAME"; exit 1 ;;
esac
if [ "$(id -u)" -ne 0 ]; then
  echo "Run this as root (or with sudo)."; exit 1
fi

echo "== Checking that $NAME points at this server"
export DEBIAN_FRONTEND=noninteractive
apt-get update -y
apt-get install -y curl ufw debian-keyring debian-archive-keyring apt-transport-https gnupg
MINE="$(curl -4 -s --max-time 10 https://api.ipify.org || true)"
THEIRS="$(getent ahostsv4 "$NAME" | awk 'NR==1{print $1}' || true)"
if [ -z "$THEIRS" ]; then
  echo "$NAME does not point anywhere yet."
  echo "Add an A record for it holding this server's address${MINE:+ ($MINE)}, wait a few minutes, and run this again."
  exit 1
fi
if [ -n "$MINE" ] && [ "$MINE" != "$THEIRS" ]; then
  echo "$NAME points at $THEIRS, but this server is $MINE."
  echo "Correct the A record, wait a few minutes, and run this again. If the name is behind"
  echo "Cloudflare, switch its cloud to grey (DNS only) while this script runs."
  exit 1
fi

echo "== Checking that the explorer answers on this machine"
if ! curl -s --max-time 5 "http://127.0.0.1:$PORT/api/status" | grep -q '"network"'; then
  echo "Nothing answered on port $PORT. Is the $NETWORK explorer running? (systemctl status cvn-explorer-$NETWORK)"
  exit 1
fi

echo "== Installing Caddy"
if ! command -v caddy >/dev/null 2>&1; then
  curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' | gpg --dearmor --yes -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
  curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' > /etc/apt/sources.list.d/caddy-stable.list
  apt-get update -y
  apt-get install -y caddy
fi

echo "== Writing /etc/caddy/cvn_explorer_$NETWORK.caddy"
cat > "/etc/caddy/cvn_explorer_$NETWORK.caddy" <<EOF
# Written by the explorer's deploy/install_https.sh. Running that script
# again replaces it.
$NAME {
	encode gzip
	# The explorer only answers requests to read. Nothing is ever sent to it,
	# so a request that carries a body of any size is turned away here.
	request_body {
		max_size 1KB
	}
	reverse_proxy 127.0.0.1:$PORT
}
EOF
IMPORT_LINE="import /etc/caddy/cvn_explorer_*.caddy"
if [ ! -f /etc/caddy/Caddyfile ] || { grep -q "/usr/share/caddy" /etc/caddy/Caddyfile && ! grep -q "Written by" /etc/caddy/Caddyfile; }; then
  # No Caddyfile, or the sample one Caddy is installed with, which shows
  # Caddy's own welcome page to anyone who asks this server by its number.
  cat > /etc/caddy/Caddyfile <<EOF
# Written by the explorer's deploy/install_https.sh.
$IMPORT_LINE
EOF
elif ! grep -qF "$IMPORT_LINE" /etc/caddy/Caddyfile; then
  # A Caddyfile somebody wrote: it is kept, and one line is added.
  cp -p /etc/caddy/Caddyfile "/etc/caddy/Caddyfile.before-explorer-$(date +%Y%m%d-%H%M%S)"
  printf '\n# Added by deploy/install_https.sh of the explorer.\n%s\n' "$IMPORT_LINE" >> /etc/caddy/Caddyfile
fi
if ! caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile >/dev/null 2>&1; then
  echo "Caddy does not accept its settings as they now stand. It has not been restarted."
  echo "To see why:  caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile"
  exit 1
fi

echo "== Opening ports 80 and 443"
# The rules are added whether or not the firewall is on. This script does
# not turn it on: on a server whose remote login is on a port of its own,
# that would lock its owner out.
ufw allow 80/tcp  >/dev/null
ufw allow 443/tcp >/dev/null

systemctl enable caddy >/dev/null 2>&1 || true
systemctl restart caddy

echo "== Waiting for the certificate"
for _ in $(seq 1 30); do
  if curl -s --max-time 5 "https://$NAME/api/status" | grep -q '"network"'; then
    echo
    echo "Done. https://$NAME/ is the $NETWORK explorer, with a certificate that renews by itself."
    echo "  For trackers:  https://$NAME/api/supply  and  https://$NAME/api/network"
    echo "  If the name goes behind Cloudflare, add a rule there that lets CoinGecko's requests"
    echo "  through to /api/supply (the README, section 7, names the two headers)."
    exit 0
  fi
  sleep 2
done
echo
echo "Caddy is running, but https://$NAME/ did not answer within a minute."
echo "If the hosting company has a firewall of its own in front of this server,"
echo "open ports 80 and 443 there too. To see what Caddy says:  journalctl -u caddy -n 40"
exit 1
