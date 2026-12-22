#!/usr/bin/env bash
set -uo pipefail
# Post-deploy checks for the Oracle A1 stack. Run ON the VM.
# Usage: ./scripts/verify.sh [domain]
# Exit code is non-zero if a hard check fails; warnings do not fail the run.

DOMAIN="${1:-your-name.duckdns.org}"
STACK_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$STACK_DIR"
FAIL=0

ok()   { printf 'OK    %s\n' "$1"; }
warn() { printf 'WARN  %s\n' "$1"; }
bad()  { printf 'FAIL  %s\n' "$1"; FAIL=1; }

echo "== Containers =="
if command -v docker >/dev/null 2>&1; then
  docker compose ps || bad "docker compose ps failed"
  for c in wg-easy caddy; do
    state="$(docker inspect -f '{{.State.Status}}' "$c" 2>/dev/null || echo missing)"
    if [[ "$state" == "running" ]]; then ok "$c running"; else bad "$c state=$state"; fi
  done
else
  bad "docker not found (run docker-setup.sh first)"
fi

echo "== Listening ports (expect 51820/udp, 80, 443; 51821 only on 127.0.0.1) =="
if command -v ss >/dev/null 2>&1; then
  ss -tulnp 2>/dev/null | grep -E ':(51820|51821|80|443)\b' || warn "no matching listeners shown (may need sudo)"
  if ss -tlnp 2>/dev/null | grep -qE '(^|\s)(0\.0\.0\.0|\*|\[::\]):51821\b'; then
    bad "51821 appears publicly bound — admin UI must stay on 127.0.0.1"
  else
    ok "51821 not publicly bound"
  fi
else
  warn "ss not available; check ports manually"
fi

echo "== DNS + HTTPS for $DOMAIN =="
if command -v getent >/dev/null 2>&1; then
  resolved="$(getent hosts "$DOMAIN" | awk '{print $1}' | head -n1 || true)"
  if [[ -n "${resolved:-}" ]]; then ok "DNS resolves to $resolved"; else warn "DNS does not resolve yet (update DuckDNS to the VM Reserved IP)"; fi
fi
if command -v curl >/dev/null 2>&1; then
  code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 15 "https://$DOMAIN/" 2>/dev/null || true)"
  code="${code:-000}"
  if [[ "$code" == "200" ]]; then ok "https://$DOMAIN/ returns 200"; else warn "https://$DOMAIN/ returns $code (certificate may still be issuing; check: docker compose logs caddy)"; fi
fi

echo "== WireGuard =="
if command -v docker >/dev/null 2>&1; then
  if docker exec wg-easy wg show 2>/dev/null | head -n 20; then
    ok "wg show responded (clients appear after first connection)"
  else
    warn "wg show unavailable inside wg-easy; check: docker compose logs wg-easy"
  fi
fi

echo "== Recent Caddy log (certificate lines) =="
if command -v docker >/dev/null 2>&1; then
  docker compose logs --tail=30 caddy 2>/dev/null | grep -iE 'certificate|error|tls' | tail -n 10 || true
fi

cat <<'EOF'

Manual checks this script cannot do:
- OCI Security List has UDP 51820, TCP 80, TCP 443, UDP 443 open.
- Phone on WireGuard can open the site, then Claude / ChatGPT (direct Oracle IP first).
- OCI Billing shows 0 cost and a budget alert exists.
EOF

if [[ "$FAIL" == "1" ]]; then
  echo "Result: FAIL (see above)"
  exit 1
fi
echo "Result: OK (warnings, if any, are listed above)"
