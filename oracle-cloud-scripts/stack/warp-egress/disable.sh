#!/usr/bin/env bash
# Disable WARP split egress and return to plain Oracle-IP egress.
# Safe to run anytime; every step tolerates "not present".
set -uo pipefail
cd "$(dirname "$0")/.."

nft delete table inet singbox 2>/dev/null || true
ip rule del fwmark 255 lookup 100 2>/dev/null || true
ip route del local 0.0.0.0/0 dev lo table 100 2>/dev/null || true
systemctl stop sing-box 2>/dev/null || true
pkill -x sing-box 2>/dev/null || true

echo "Disabled. VPN clients now egress via the Oracle public IP again."
echo "warp-wireproxy container is left running (harmless); stop it with:"
echo "  docker compose -f docker-compose.yml -f warp-egress/docker-compose.warp.yml stop warp-wireproxy"
