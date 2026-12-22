#!/usr/bin/env bash
set -euo pipefail
# One-click deploy for the Oracle A1 stack (wg-easy + Caddy).
# Run ON the VM, from the stack directory, after docker-setup.sh.
#
# Usage:
#   ./scripts/deploy.sh                      # prompts for domain + wg-easy admin password
#   ./scripts/deploy.sh --domain your-name.duckdns.org
#   ./scripts/deploy.sh --dry-run --domain your-name.duckdns.org --password-hash '$2a$...'
#
# Safety:
# - Backs up docker-compose.yml and Caddyfile before editing (timestamped .bak).
# - Never opens wg-easy admin port 51821 publicly; it stays on 127.0.0.1 (SSH tunnel).
# - The admin password is read hidden, used once to generate the bcrypt hash,
#   and never printed or written anywhere except as a hash in docker-compose.yml.
# - Re-running with the same inputs is idempotent.

DRY_RUN=0
DOMAIN=""
PASSWORD_HASH=""
OPEN_FIREWALL=1

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) DRY_RUN=1; shift ;;
    --domain) DOMAIN="${2:-}"; shift 2 ;;
    --password-hash) PASSWORD_HASH="${2:-}"; shift 2 ;;
    --no-firewall) OPEN_FIREWALL=0; shift ;;
    -h|--help)
      echo "Usage: $0 [--domain <duckdns-subdomain>] [--password-hash <hash>] [--dry-run] [--no-firewall]"
      exit 0 ;;
    *) echo "Unknown argument: $1" >&2; exit 2 ;;
  esac
done

STACK_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$STACK_DIR"

run() {
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '[dry-run] %s\n' "$*"
  else
    "$@"
  fi
}

# --- inputs ---------------------------------------------------------------
if [[ -z "$DOMAIN" ]]; then
  if [[ "$DRY_RUN" == "1" ]]; then
    DOMAIN="your-name.duckdns.org"
  else
    read -r -p "DuckDNS subdomain [your-name.duckdns.org]: " DOMAIN || true
    DOMAIN="${DOMAIN:-your-name.duckdns.org}"
  fi
fi

# Basic domain sanity: labels of letters/digits/hyphens separated by dots.
if ! [[ "$DOMAIN" =~ ^[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$ ]]; then
  echo "Domain looks invalid: $DOMAIN" >&2
  exit 2
fi

HAVE_DOCKER=0
if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then
  HAVE_DOCKER=1
fi
if [[ "$HAVE_DOCKER" == "0" && "$DRY_RUN" == "0" ]]; then
  echo "Docker Compose not found. Run docker-setup.sh first, log in again, then re-run this script." >&2
  exit 1
fi

if [[ -z "$PASSWORD_HASH" ]]; then
  if [[ "$DRY_RUN" == "1" ]]; then
    PASSWORD_HASH='$2a$12$dryrunplaceholderhashvalue00000000000000000000000000000'
  else
    read -r -s -p "Set wg-easy admin password (hidden): " WG_PW; echo
    read -r -s -p "Repeat admin password: " WG_PW2; echo
    if [[ -z "$WG_PW" || "$WG_PW" != "$WG_PW2" ]]; then
      echo "Passwords empty or do not match; nothing changed." >&2
      exit 2
    fi
    # wgpw prints the bcrypt hash; take the last non-empty line.
    PASSWORD_HASH="$(docker run --rm ghcr.io/wg-easy/wg-easy:14 wgpw "$WG_PW" | awk 'NF{line=$0} END{print line}')"
    unset WG_PW WG_PW2
    if [[ -z "$PASSWORD_HASH" || "$PASSWORD_HASH" != \$2* ]]; then
      echo "Could not generate the password hash. Generate it manually:" >&2
      echo "  docker run --rm ghcr.io/wg-easy/wg-easy:14 wgpw 'your-password'" >&2
      echo "then re-run with --password-hash '<hash>'." >&2
      exit 1
    fi
  fi
fi

# Compose needs literal $ escaped as $$ in environment values.
ESCAPED_HASH="${PASSWORD_HASH//\$/\$\$}"

# --- edit files (with backup) ---------------------------------------------
STAMP="$(date +%Y%m%d-%H%M%S)"
for f in docker-compose.yml Caddyfile; do
  if [[ "$DRY_RUN" == "0" ]]; then
    cp "$f" "$f.bak-$STAMP"
  else
    echo "[dry-run] would back up $f to $f.bak-$STAMP"
  fi
done

# WG_HOST and PASSWORD_HASH lines in docker-compose.yml.
# Use python3 when available for exact, anchored replacement; fall back to sed.
if command -v python3 >/dev/null 2>&1; then
  DOMAIN="$DOMAIN" ESCAPED_HASH="$ESCAPED_HASH" DRY_RUN="$DRY_RUN" python3 - <<'PY'
import os, re, pathlib
domain = os.environ["DOMAIN"]
escaped = os.environ["ESCAPED_HASH"]
dry = os.environ.get("DRY_RUN") == "1"

compose = pathlib.Path("docker-compose.yml")
text = compose.read_text()
text2, n1 = re.subn(r"(?m)^(\s*-\s*WG_HOST=).*$", lambda m: m.group(1) + domain, text)
text2, n2 = re.subn(r"(?m)^(\s*-\s*PASSWORD_HASH=).*$", lambda m: m.group(1) + escaped, text2)
if n1 != 1 or n2 != 1:
    raise SystemExit(f"compose anchors not found exactly once (WG_HOST={n1}, PASSWORD_HASH={n2}); nothing written")

caddy = pathlib.Path("Caddyfile")
ctext = caddy.read_text()
# Replace the first non-comment, non-empty line (the site address block opener).
lines = ctext.splitlines(keepends=True)
replaced = False
for i, line in enumerate(lines):
    s = line.strip()
    if s and not s.startswith("#"):
        lines[i] = f"{domain} {{\n"
        replaced = True
        break
if not replaced:
    raise SystemExit("Caddyfile site line not found; nothing written")
ctext2 = "".join(lines)

if dry:
    print(f"[dry-run] WG_HOST -> {domain}")
    print("[dry-run] PASSWORD_HASH -> (hash set, $$-escaped)")
    print(f"[dry-run] Caddyfile site -> {domain}")
else:
    compose.write_text(text2)
    caddy.write_text(ctext2)
    print(f"Updated WG_HOST and Caddyfile site to {domain}; password hash set.")
PY
else
  # sed fallback (| delimiter; hash may contain / and . but not |)
  if [[ "$DRY_RUN" == "1" ]]; then
    echo "[dry-run] sed would set WG_HOST=$DOMAIN and PASSWORD_HASH (escaped)"
  else
    sed -i "s|^\([[:space:]]*-[[:space:]]*WG_HOST=\).*|\1$DOMAIN|" docker-compose.yml
    sed -i "s|^\([[:space:]]*-[[:space:]]*PASSWORD_HASH=\).*|\1$ESCAPED_HASH|" docker-compose.yml
    echo "Updated docker-compose.yml via sed (set the Caddyfile domain line to $DOMAIN by hand if needed)."
  fi
fi

# --- validate ---------------------------------------------------------------
if [[ "$HAVE_DOCKER" == "1" ]]; then
  run docker compose config -q
  echo "docker compose config: OK"
elif command -v python3 >/dev/null 2>&1; then
  python3 -c "import yaml; yaml.safe_load(open('docker-compose.yml')); print('compose YAML: OK (docker not present here)')"
fi

# --- host firewall (Oracle Ubuntu images default to SSH-only) --------------
if [[ "$OPEN_FIREWALL" == "1" ]]; then
  echo "Host firewall: opening UDP 51820, TCP 80, TCP 443, UDP 443 (idempotent)."
  echo "Reminder: the same ports must also be opened in the OCI Security List."
  for spec in "udp 51820" "tcp 80" "tcp 443" "udp 443"; do
    set -- $spec
    proto="$1"; port="$2"
    if [[ "$DRY_RUN" == "1" ]]; then
      echo "[dry-run] sudo iptables -C INPUT -p $proto --dport $port -j ACCEPT || sudo iptables -I INPUT -p $proto --dport $port -j ACCEPT"
    else
      if sudo iptables -C INPUT -p "$proto" --dport "$port" -j ACCEPT 2>/dev/null; then
        echo "  $proto/$port already open"
      else
        sudo iptables -I INPUT -p "$proto" --dport "$port" -j ACCEPT
        echo "  $proto/$port opened"
      fi
    fi
  done
  if [[ "$DRY_RUN" == "0" ]]; then
    if [[ -d /etc/iptables ]]; then
      sudo sh -c 'iptables-save > /etc/iptables/rules.v4' || echo "  (could not persist rules; they still apply until reboot)"
    else
      echo "  (no /etc/iptables dir; rules apply until reboot — install iptables-persistent to persist)"
    fi
  fi
fi

# --- start ------------------------------------------------------------------
run docker compose up -d
if [[ "$DRY_RUN" == "0" ]]; then
  docker compose ps
fi

cat <<EOF

Done. Next steps:
1) DuckDNS: point $DOMAIN at this VM's Reserved public IP
   (duckdns.org -> update IP). Caddy will retry the HTTPS certificate
   automatically once DNS resolves here and 80/443 are open in OCI.
2) wg-easy admin UI (never public): from your computer run
     ssh -L 51821:127.0.0.1:51821 ubuntu@<VM_PUBLIC_IP>
   then open http://127.0.0.1:51821 and log in with the password you set.
   Create one client per device and scan the QR code with the WireGuard app.
3) Test from the phone on WireGuard: open https://$DOMAIN (your site),
   then Claude / ChatGPT. Only if the AI sites loop on verification,
   enable the WARP split-routing per warp-egress/README.md.
4) Verify anytime with: ./scripts/verify.sh $DOMAIN
   Back up with:         ./scripts/backup.sh
EOF
