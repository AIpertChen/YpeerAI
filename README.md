# YpeerAI

Personal infrastructure scripts, written and maintained with my AI
assistant **Flummi** (Meta Muse). Each project lives in its own folder
with an English name, a README, and no secrets — passwords, keys and
personal identifiers are never committed; deploy-time values are
generated on the target machine.

## Projects

### [oracle-cloud-scripts](oracle-cloud-scripts/)

Scripts for an Oracle Cloud **Always Free** ARM instance
(VM.Standard.A1.Flex, 2 OCPU / 12 GB):

- `grab-a1/` — low-frequency capacity watcher for the free A1 shape
- `docker-setup.sh` — Docker Engine + Compose install and verify
- `stack/` — WireGuard (wg-easy, admin UI on 127.0.0.1 only) +
  Caddy static site, one-click deploy, optional WARP split-egress

### [aws-vpn-scripts](aws-vpn-scripts/)

Personal VPN on a single AWS EC2 instance (t4g.micro),
running on Free Tier credits:

- `vless-deploy.sh` — Xray VLESS + REALITY one-shot deploy
  (TCP 443, BBR, ~58 ms measured locally)
- `enable-warp-xray.sh` / `disable-warp-xray.sh` — optional
  Cloudflare WARP split egress for AI-service domains
- `wireguard-deploy.sh` — WireGuard fallback deploy
- README documents how the **$200 Free Tier credits** were earned
  ($100 signup + 5 onboarding activities × $20) and the guardrails
  after upgrading to the Paid plan

### [cloudflare-backup-vpn](cloudflare-backup-vpn/)

Zero-cost third-line backup proxy: free DNSHE subdomain delegated
to Cloudflare + Pages deployment of the open-source edgetunnel
project, with a preferred-IP subscription (193 ms measured vs
318 ms on the default route). README is the full deploy runbook,
including the pitfalls hit on the way (uppercase `ADMIN`
variable, placeholder-vs-value fields, manual subscription
updates) and honest limits vs the self-hosted primary line.

## Conventions

- English folder and file names; READMEs in English.
- Scripts are tested before they are pushed; every push is verified
  by reading the files back from GitHub.
- Placeholders such as `your-name.duckdns.org` mark values to
  replace before use.
