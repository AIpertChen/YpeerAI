# aws-vpn-scripts

Personal VPN on a single AWS EC2 instance (t4g.micro, Ubuntu 24.04 ARM,
Singapore region), paid from the AWS Free Tier credits described below.
Measured from Wuhan, China: ~58 ms ping, ~60 ms client latency.

## Scripts

- `vless-deploy.sh` — one-shot deploy of Xray VLESS + REALITY
  (TCP 443, xtls-rprx-vision, SNI `www.microsoft.com`), with BBR + fq,
  2 GiB swap, persisted params, and `~/vless/show-link.sh` to
  regenerate the client import link after binding an Elastic IP.
  Handles all three `xray x25519` output formats.
  Usage: `NODE_NAME=aws-sg bash vless-deploy.sh`
- `enable-warp-xray.sh` / `disable-warp-xray.sh` — optional split
  egress: route AI-service domains through Cloudflare WARP, keep
  everything else on direct egress. Enable only if the instance IP
  gets blocked by a service you need.
- `wireguard-deploy.sh` — fallback WireGuard deploy (IPv4-only full
  tunnel, MTU 1280) if VLESS ever needs replacing.

## Instance recipe

- t4g.micro (2 vCPU / 1 GiB ARM), Ubuntu 24.04 ARM64, 20 GiB gp3,
  CPU credits: Standard, Elastic IP attached.
- Security group inbound: TCP 443 only. SSH 22 is opened temporarily
  for maintenance, then removed; day-to-day SSH goes through the
  VPN tunnel.
- Monthly cost ≈ $13.31 = instance $7.74 + public IPv4 $3.65 +
  20 GiB gp3 $1.92. Egress: first 100 GB/month free account-wide,
  then ≈ $0.12/GB (Singapore). Prefer 720p for YouTube.
- Clients: Streisand / Shadowrocket on iPhone (split routing:
  `geosite:cn` → direct, `geoip:cn` → direct, fallback → proxy),
  v2rayN on Windows (assign Xray core to VLESS, judge by
  true-connection delay, not Tcping).

## Getting the $200 Free Tier credits (detailed)

New AWS accounts (post July 2025 policy) get credits instead of the
old 750 h/month t2.micro offer:

- **$100** signup credit for choosing the **Free plan**.
- **Up to $100 more** from onboarding activities: 7 activities,
  complete any 5, **$20 each**.
- Credits are valid 12 months. The Free plan itself lasts 6 months;
  when credits run out or the plan expires the account closes with
  no charges. To use credits for the full 12 months, upgrade to the
  **Paid plan** before the Free plan expires — remaining credits
  stay usable, but overspend then bills your card for real, so set
  a budget alert first.

### The 5 activities done here (of 7; Amplify and RDS skipped)

RDS was skipped because it provisions slowly and a forgotten
instance costs ≈ $12/month. Amplify was skipped as unnecessary.

1. **AWS Budgets** — create a monthly cost budget (here: $17/month)
   with email alerts. Confirm both alert recipients show Verified.
   Budgets only alert; they never hard-cap spending.
2. **Amazon DynamoDB** — create a table (any name/keys), wait until
   the Explore AWS widget marks the activity complete, then delete
   the table.
3. **AWS Lambda** — create a function **and enable a Function URL**
   (auth type NONE for the test). Clicking Test alone does NOT
   complete the activity. Invoke the URL once, wait for the widget,
   then delete the function.
4. **Amazon Bedrock** — open the Playground and run a small model
   (Amazon Nova Micro/Lite is the safest pick; third-party models
   such as Claude can trigger a Marketplace verification detour).
   Note: even if the Playground returns an enterprise-allowlist
   error, the widget may still count the activity as complete —
   check the widget before trying alternatives.
5. **Amazon EC2** — launch a throwaway instance, then terminate it.
   Termination itself is the completion condition. Use a separate
   temporary instance; never terminate a production instance for
   this.

### Order of operations (important)

1. Sign up, choose Free plan, collect the $100 signup credit.
2. Complete the 5 activities **before** enabling advanced features
   or joining an organization — enabling advanced features stops
   you from earning further activity credits.
3. Verify: Explore AWS widget shows 5/5 activities and
   $100/$100 activity credits; Billing → Credits shows 6 active
   credits ($100 + 5 × $20 = $200). Balance slightly below $200 is
   normal if a running instance has already consumed some.
4. Only then upgrade to Paid plan (spend limit $20/month, cost
   control = "stop launching new resources" only — never the
   option that pauses your highest-cost driver, it would pause
   the VPN instance) and unlock extra regions if needed.
5. Delete all activity resources (table, function, throwaway
   instance) so nothing bills silently.

### Guardrails after upgrading

- Paid plan has no zero-charge hard cap; credits + budget alerts
  are the only guardrails. Check Billing and Data Transfer monthly.
- At ≈ $13.31/month, $200 covers about 15 months of runtime, but
  credits expire at 12 months (≈ $160 usable). Review before
  expiry: pay ≈ $13.31/month, migrate to a free tier elsewhere,
  or shut down.
- Never create a second account to farm credits again.
