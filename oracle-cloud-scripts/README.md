# oracle-cloud-scripts

Personal scripts for running a small self-hosted stack on an Oracle Cloud
Always Free ARM instance (VM.Standard.A1.Flex).

## Contents

- `grab-a1/grab-a1.sh` — low-frequency capacity watcher for the free
  A1.Flex shape: checks quota first, rotates fault domains, tries
  1 OCPU / 6 GB first, backs off on HTTP 429, stops on success.
- `docker-setup.sh` — installs and verifies Docker Engine + Compose
  plugin on Ubuntu 24.04 ARM64.
- `stack/` — Docker Compose stack:
  - WireGuard VPN via wg-easy (admin UI bound to 127.0.0.1 only)
  - Caddy reverse proxy with automatic HTTPS for a static site
  - `stack/scripts/deploy.sh` — one-click deploy (prompts for domain
    and admin password), `verify.sh` — post-deploy checks,
    `backup.sh` — config backup
  - `stack/warp-egress/` — optional Cloudflare WARP split-egress
    (sing-box + nftables tproxy), enable only if the instance IP is
    blocked by a service you need

## Notes

- Replace `your-name.duckdns.org` with your own subdomain before use.
- No secrets are stored in this repo; passwords and hashes are
  generated at deploy time.
