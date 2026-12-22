#!/usr/bin/env bash
# Enable WARP split egress: AI domains via WARP, everything else direct.
# Run on the Oracle VM as root (sudo), from the stack directory, AFTER:
#   1) wg-easy is up and a client can browse via the Oracle IP
#   2) warp-wireproxy is up:  docker compose -f docker-compose.yml \
#        -f warp-egress/docker-compose.warp.yml up -d warp-wireproxy
#   3) sing-box (linux/arm64) is installed:  sing-box version
#      Install guide: https://sing-box.sagernet.org/installation/package-manager/
set -euo pipefail
cd "$(dirname "$0")/.."

command -v sing-box >/dev/null || { echo "sing-box not installed; see header"; exit 1; }
command -v nft >/dev/null || { echo "nftables not installed"; exit 1; }

# Validate sing-box config against the installed version first.
sing-box check -c warp-egress/sing-box.json

# Detect the Docker bridge interface carrying wg-easy traffic.
NETID="$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.NetworkID}}{{end}}' wg-easy | cut -c1-12)"
IFACE="br-${NETID}"
ip link show "$IFACE" >/dev/null 2>&1 || IFACE="docker0"
echo "Using bridge interface: $IFACE"

# Policy routing for TPROXY (table 100 -> local delivery).
ip rule add fwmark 255 lookup 100 2>/dev/null || true
ip route add local 0.0.0.0/0 dev lo table 100 2>/dev/null || true

sed "s/__BRIDGE_IFACE__/$IFACE/" warp-egress/singbox-tproxy.nft > /tmp/singbox-tproxy.nft
nft -c -f /tmp/singbox-tproxy.nft
nft -f /tmp/singbox-tproxy.nft

# Start sing-box (systemd if available, else nohup).
cp warp-egress/sing-box.json /etc/sing-box/config.json 2>/dev/null || true
if systemctl list-unit-files 2>/dev/null | grep -q '^sing-box'; then
  systemctl restart sing-box
else
  pkill -x sing-box 2>/dev/null || true
  nohup sing-box run -c warp-egress/sing-box.json >/var/log/sing-box.log 2>&1 &
fi

echo "Enabled. Now run warp-egress/verify.sh and test from a VPN client."
echo "To undo everything: warp-egress/disable.sh"
