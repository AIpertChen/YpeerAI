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

### [RouteForgeRs](RouteForgeRs/)

Rust desktop tool (egui, single portable exe + SQLite) that finds the
best Cloudflare **entry x exit** combination for a free backup line:
entry IP scanning with colo detection, exit ProxyIP evaluation,
combination ranking, config export and scheduled re-checks. It sells
line diagnosis/optimization, not nodes. GUI-first; all five pages
landed (v0.7.2): entry scan, config export (edgetunnel/V2rayN/Clash),
exit evaluation, combination ranking with one-click optimize,
scheduled monitor re-checks with history trend, and an end-to-end
true-connection probe (entry x exit matrix over WS+VLESS, with the
no-ProxyIP direct baseline ranked alongside pinned ProxyIPs). Global task progress
stays visible in the top bar across pages. The app icon is generated
from Rust code at build time, so the repo is text-only.

## Conventions

- English folder and file names; READMEs in English.
- Scripts are tested before they are pushed; every push is verified
  by reading the files back from GitHub.
- Placeholders such as `your-name.duckdns.org` mark values to
  replace before use.
