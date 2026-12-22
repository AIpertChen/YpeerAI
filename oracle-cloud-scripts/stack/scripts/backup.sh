#!/usr/bin/env bash
set -euo pipefail
# Back up everything needed to rebuild this stack on a fresh VM in ~30 minutes.
# Run ON the VM from anywhere: ./scripts/backup.sh [--dry-run]
# Output: ~/oracle-stack-backup-YYYYMMDD-HHMM.tar.gz
# Contains wg-easy data (client keys — treat the archive as secret),
# Caddy data/config volumes, compose/Caddyfile/site and these scripts.
# Copy the archive off the VM (scp to your computer). Restore = unpack into
# a stack directory, recreate the caddy volumes from the tarballs inside,
# then ./scripts/deploy.sh --domain <same domain> --password-hash <hash in compose>.

DRY_RUN=0
[[ "${1:-}" == "--dry-run" ]] && DRY_RUN=1

STACK_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
STAMP="$(date +%Y%m%d-%H%M)"
OUT="$HOME/oracle-stack-backup-$STAMP.tar.gz"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "Stack dir: $STACK_DIR"
echo "Archive:   $OUT"

if [[ "$DRY_RUN" == "1" ]]; then
  echo "[dry-run] would copy: docker-compose.yml Caddyfile site/ scripts/ warp-egress/ wg-data/ (if present)"
  echo "[dry-run] would export docker volumes: caddy-data, caddy-config (via alpine tar)"
  echo "[dry-run] would write $OUT"
  exit 0
fi

mkdir -p "$WORK/stack"
cp "$STACK_DIR/docker-compose.yml" "$STACK_DIR/Caddyfile" "$WORK/stack/"
cp -R "$STACK_DIR/site" "$STACK_DIR/scripts" "$WORK/stack/"
[[ -d "$STACK_DIR/warp-egress" ]] && cp -R "$STACK_DIR/warp-egress" "$WORK/stack/"
if [[ -d "$STACK_DIR/wg-data" ]]; then
  cp -R "$STACK_DIR/wg-data" "$WORK/stack/"
else
  echo "Note: wg-data not present yet (no clients created?) — backing up config only."
fi

# Named volumes hold Caddy certificates/state; export each if it exists.
for vol in caddy-data caddy-config; do
  full="$(docker volume ls -q | grep -E "(^|_)${vol}$" | head -n1 || true)"
  if [[ -n "${full:-}" ]]; then
    docker run --rm -v "$full:/data:ro" -v "$WORK:/backup" alpine \
      tar -czf "/backup/$vol.tar.gz" -C /data . 
    echo "Exported volume $full"
  else
    echo "Note: volume $vol not found; skipped."
  fi
done

tar -czf "$OUT" -C "$WORK" .
chmod 600 "$OUT"
echo "Done: $OUT ($(du -h "$OUT" | awk '{print $1}'))"
echo "Copy it off the VM now, e.g.:  scp ubuntu@<VM_PUBLIC_IP>:$OUT ."
echo "Treat the archive as secret: it contains WireGuard client keys."
