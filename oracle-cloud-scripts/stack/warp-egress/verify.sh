#!/usr/bin/env bash
# Verify WARP split egress. Run on the VM after enable.sh.
set -uo pipefail

echo "== WARP SOCKS egress (expect warp=on, loc=US) =="
curl -s -x socks5h://127.0.0.1:1080 https://www.cloudflare.com/cdn-cgi/trace | grep -E '^(ip|loc|warp|colo)=' || echo "SOCKS check FAILED"

echo
echo "== Direct egress (Oracle IP, expect warp=off) =="
curl -s https://www.cloudflare.com/cdn-cgi/trace | grep -E '^(ip|loc|warp|colo)=' || echo "direct check FAILED"

echo
echo "== sing-box / nftables state =="
sing-box check -c "$(dirname "$0")/sing-box.json" && echo "sing-box config OK"
nft list table inet singbox 2>/dev/null || echo "nft table inet singbox NOT loaded"
wg show 2>/dev/null | head -n 20 || docker exec wg-easy wg show 2>/dev/null | head -n 20 || true

echo
echo "== From a VPN client (phone/laptop), manually verify =="
echo "1) Non-AI site shows the Oracle IP; claude.ai / chatgpt.com load without a challenge loop."
echo "2) Log in to Claude and ChatGPT; send a message; upload a file in ChatGPT (tests oaiusercontent.com)."
echo "3) If login loops: disable.sh, retest direct; WARP is a second lottery ticket, not a guarantee."
