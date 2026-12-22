#!/usr/bin/env bash
# AWS EC2 VPN-only deploy: Docker + wg-easy (WireGuard), Ubuntu 24.04 ARM64.
# Run ON the EC2 instance over SSH, after an Elastic IP is associated.
# Usage:
#   ./aws-vpn-deploy.sh              # auto-detect public IPv4 via IMDSv2
#   ./aws-vpn-deploy.sh 1.2.3.4      # use this public IPv4 (Elastic IP)
#   ./aws-vpn-deploy.sh --dry-run    # print what would happen, change nothing
#
# Safety:
# - wg-easy admin UI binds to 127.0.0.1:51821 only (reach it via SSH tunnel).
# - Clients get IPv4-only full tunnel (server has no IPv6; ::/0 would
#   blackhole client IPv6) and MTU 1280 (avoids fragmentation stalls on
#   carrier/PPPoE paths; raise to 1420 later if the path proves clean).
# - The admin password is read hidden, used once to make a bcrypt hash,
#   and never printed or stored except as that hash in docker-compose.yml.
# - Re-running backs up the previous docker-compose.yml first.
set -euo pipefail

DRY_RUN=0
PUBLIC_IP=""
for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=1 ;;
    *) PUBLIC_IP="$arg" ;;
  esac
done

run() {
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '[dry-run] %s\n' "$*"
  else
    "$@"
  fi
}

# --- public IP --------------------------------------------------------------
if [[ -z "$PUBLIC_IP" ]]; then
  if [[ "$DRY_RUN" == "1" ]]; then
    PUBLIC_IP="203.0.113.10"
  else
    TOKEN="$(curl -s --max-time 5 -X PUT 'http://169.254.169.254/latest/api/token' \
      -H 'X-aws-ec2-metadata-token-ttl-seconds: 300' || true)"
    if [[ -n "$TOKEN" ]]; then
      PUBLIC_IP="$(curl -s --max-time 5 -H "X-aws-ec2-metadata-token: $TOKEN" \
        'http://169.254.169.254/latest/meta-data/public-ipv4' || true)"
    fi
    if [[ -z "$PUBLIC_IP" ]]; then
      PUBLIC_IP="$(curl -s --max-time 10 https://api.ipify.org || true)"
    fi
  fi
fi
if ! [[ "$PUBLIC_IP" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Could not determine a public IPv4. Re-run as: $0 <Elastic-IP>" >&2
  exit 1
fi
echo "Using public IPv4 (WG_HOST): $PUBLIC_IP"

# --- swap (t4g.micro has 1 GiB RAM; 1 GiB swap smooths apt/docker peaks) ----
if [[ "$DRY_RUN" == "0" ]] && ! swapon --show | grep -q '/swapfile'; then
  echo "Creating 1 GiB swapfile..."
  sudo fallocate -l 1G /swapfile
  sudo chmod 600 /swapfile
  sudo mkswap /swapfile >/dev/null
  sudo swapon /swapfile
  grep -q '/swapfile' /etc/fstab || echo '/swapfile none swap sw 0 0' | sudo tee -a /etc/fstab >/dev/null
fi

# --- Docker -----------------------------------------------------------------
if ! command -v docker >/dev/null 2>&1; then
  echo "Installing Docker (official apt repo)..."
  run sudo apt-get update -y
  run sudo apt-get install -y ca-certificates curl gnupg
  if [[ "$DRY_RUN" == "0" ]]; then
    sudo install -m 0755 -d /etc/apt/keyrings
    curl -fsSL https://download.docker.com/linux/ubuntu/gpg \
      | sudo gpg --dearmor --yes -o /etc/apt/keyrings/docker.gpg
    sudo chmod a+r /etc/apt/keyrings/docker.gpg
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.gpg] https://download.docker.com/linux/ubuntu $(. /etc/os-release && echo "$VERSION_CODENAME") stable" \
      | sudo tee /etc/apt/sources.list.d/docker.list >/dev/null
    sudo apt-get update -y
    sudo apt-get install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
  fi
fi

# --- wg-easy admin password hash ---------------------------------------------
if [[ "$DRY_RUN" == "1" ]]; then
  PASSWORD_HASH='$2a$12$dryrunplaceholderhashvalue00000000000000000000000000000'
else
  read -r -s -p "Set wg-easy admin password (hidden): " WG_PW; echo
  read -r -s -p "Repeat admin password: " WG_PW2; echo
  if [[ -z "$WG_PW" || "$WG_PW" != "$WG_PW2" ]]; then
    echo "Passwords empty or do not match; nothing changed." >&2
    exit 2
  fi
  PASSWORD_HASH="$(sudo docker run --rm ghcr.io/wg-easy/wg-easy:14 wgpw "$WG_PW" | awk 'NF{line=$0} END{print line}')"
  unset WG_PW WG_PW2
  if [[ -z "$PASSWORD_HASH" || "$PASSWORD_HASH" != \$2* ]]; then
    echo "Could not generate password hash." >&2
    exit 1
  fi
fi
ESCAPED_HASH="${PASSWORD_HASH//\$/\$\$}"

# --- compose file --------------------------------------------------------------
APP_DIR="$HOME/aws-vpn"
run mkdir -p "$APP_DIR"
COMPOSE="$APP_DIR/docker-compose.yml"
if [[ "$DRY_RUN" == "0" && -f "$COMPOSE" ]]; then
  cp "$COMPOSE" "$COMPOSE.bak-$(date +%Y%m%d-%H%M%S)"
  echo "Backed up existing docker-compose.yml"
fi

COMPOSE_CONTENT="$(cat <<EOF
services:
  wg-easy:
    image: ghcr.io/wg-easy/wg-easy:14
    container_name: wg-easy
    restart: unless-stopped
    environment:
      - WG_HOST=$PUBLIC_IP
      - PASSWORD_HASH=$ESCAPED_HASH
      - WG_PORT=51820
      - WG_DEFAULT_DNS=1.1.1.1
      - WG_ALLOWED_IPS=0.0.0.0/0
      - WG_MTU=1280
      - WG_PERSISTENT_KEEPALIVE=25
    volumes:
      - ./wg-data:/etc/wireguard
    ports:
      - "51820:51820/udp"
      - "127.0.0.1:51821:51821/tcp"
    cap_add:
      - NET_ADMIN
      - SYS_MODULE
    sysctls:
      - net.ipv4.ip_forward=1
      - net.ipv4.conf.all.src_valid_mark=1
EOF
)"

if [[ "$DRY_RUN" == "1" ]]; then
  echo "[dry-run] would write $COMPOSE with WG_HOST=$PUBLIC_IP (hash hidden)"
else
  printf '%s\n' "$COMPOSE_CONTENT" > "$COMPOSE"
  echo "Wrote $COMPOSE"
fi

# --- start & verify -------------------------------------------------------------
if [[ "$DRY_RUN" == "0" ]]; then
  (cd "$APP_DIR" && sudo docker compose config -q && echo "compose config: OK")
  (cd "$APP_DIR" && sudo docker compose up -d)
  sleep 3
  (cd "$APP_DIR" && sudo docker compose ps)
  sudo docker exec wg-easy wg show >/dev/null 2>&1 \
    && echo "WireGuard interface: OK" \
    || echo "WireGuard interface not ready yet; check: sudo docker logs wg-easy"
  sudo ss -lunp | grep -q ':51820' \
    && echo "UDP 51820 listening: OK" \
    || echo "UDP 51820 not listening yet; check logs"
fi

cat <<EOF

Done. Next steps:
1) From your computer, open an SSH tunnel to the admin UI:
   ssh -i <your-key.pem> -L 51821:127.0.0.1:51821 ubuntu@$PUBLIC_IP
2) Open http://127.0.0.1:51821 and log in with the admin password you just set.
3) Create a client (e.g. "phone"), download its config or scan the QR code
   with the WireGuard app.
4) Connect and verify: your public IP should show as $PUBLIC_IP,
   then test Claude / ChatGPT and measure ping.
Reminder: the EC2 security group must allow UDP 51820 from 0.0.0.0/0.
Do NOT open TCP 51821 in the security group.
EOF
