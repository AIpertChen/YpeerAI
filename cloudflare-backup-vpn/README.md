# cloudflare-backup-vpn

A zero-cost **third-line backup proxy** built from a free DNSHE
subdomain + Cloudflare Pages + the open-source
[edgetunnel](https://github.com/cmliu/edgetunnel) project.
Deployed and verified 2026-12-24.

This is an emergency fallback, not a primary VPN. The primary line
is a self-hosted VLESS + REALITY server
(see [aws-vpn-scripts](../aws-vpn-scripts/): ~60 ms locally,
clean dedicated IP). This Cloudflare route measured **193 ms** with
a preferred-IP subscription (318 ms on the default route) and exits
through a shared ProxyIP relay — good enough to browse and reach
AI services when the main lines are down, not good enough for
daily use or account registration.

## Architecture

```
client (V2rayN / Streisand)
  |  VLESS over WebSocket + TLS, port 443
  v
preferred Cloudflare edge IP   (SNI / Host = edt.<your-domain>)
  |
  v
Cloudflare Pages project (edgetunnel _worker.js)
  |  config + UUID stored in Workers KV
  v
ProxyIP relay  ->  target site
```

- **Domain**: free second-level domain from
  [DNSHE](https://www.dnshe.com/) (e.g. `yourname.ccwu.cc`),
  delegated to Cloudflare DNS. A domain is only a nameplate —
  neither DNSHE nor a paid registrar provides a server.
- **Compute**: Cloudflare Pages free tier runs the edgetunnel
  worker. Workers/Pages free limits apply (100k requests/day).
- **State**: one Workers KV namespace bound as variable `KV`.

## Deploy runbook

1. **Register the free domain** at DNSHE. Pick a suffix that
   Cloudflare accepts as a zone (`.ccwu.cc`, `.us.ci`, `.cc.cd`,
   `.de5.net` work; the free `.com` suffix does **not** delegate
   to Cloudflare). New domains default to 1 year, renewable free
   within 180 days before expiry; some suffixes grant 10 years.
2. **Add the domain to Cloudflare** (Free plan), note the two
   assigned nameservers (`*.ns.cloudflare.com`).
3. **Delegate at DNSHE**: domain management → DNS servers →
   replace the defaults with the two Cloudflare nameservers,
   keep "force replace conflicting records" checked. Wait for
   the zone to become Active (minutes to hours).
4. **Create the KV namespace**: Cloudflare → Storage & databases
   → Workers KV → Create instance (any name, e.g. `EDT2`).
5. **Deploy Pages**: download edgetunnel `main.zip` from GitHub,
   Cloudflare → Compute → Workers & Pages → Create application →
   Upload your static files → name the project → upload the zip.
6. **Set variables**: project → Settings → Variables and Secrets
   (production) → add `ADMIN` = a strong admin-panel password.
   The name must be **uppercase `ADMIN`**; lowercase `admin` is
   silently ignored.
7. **Bind KV**: project → Settings → Bindings → add KV namespace
   binding, variable name exactly `KV`, select the namespace
   from step 4.
8. **Redeploy** (create a new deployment and re-upload the zip)
   so variables and bindings take effect.
9. **Bind a custom domain**: project → Custom domains →
   `edt.<your-domain>`. Cloudflare creates the proxied CNAME;
   wait for status Active + SSL enabled. Do not use the root
   domain or the `*.pages.dev` address as the node host.
10. **Get the subscription**: open `https://edt.<your-domain>/admin`,
    log in with the `ADMIN` password, copy the adaptive
    subscription link, import it into V2rayN / Streisand.

## Preferred-IP subscription (the speed trick)

The default route resolves your domain to whatever Cloudflare
edge IP DNS returns — measured 318 ms on a local broadband line.
Preferred-IP mode replaces the node address with a batch of
Cloudflare IPs that test well from local carriers, while
SNI/Host stays your domain:

1. Admin panel → Preferred subscription → mode **Random
   preferred**, quantity **10**, port **443**, save.
   (The "generator" mode needs the generator address typed in
   manually — the grey text is a placeholder, saving it empty
   errors out.)
2. In V2rayN, **manually update the subscription** — preferred
   nodes only appear after an update. Update while a different
   node is active, not through the edgetunnel node itself.
3. Batch-test real latency, keep the fastest. Measured best:
   **193 ms**. Preferred IPs decay; refresh the subscription
   every week or two.

Preferred nodes are usually labelled by landing country
(SG / JP / KR and similar). The label is where that edge IP
lands when reached from mainland networks, not a guarantee of
the final exit — verify the exit IP after connecting. In this
deploy the fastest preferred node exited in Singapore through
the ProxyIP relay.

## Pitfalls hit during this deploy

- **Variable name case**: `admin` ≠ `ADMIN`. The panel still
  shows a login page, but your password is not in effect.
- **Placeholder ≠ value**: the preferred-generator field shows
  `sub.cmliussss.net` as grey placeholder text; it must be
  typed in before saving.
- **Subscription not updating**: changing panel settings does
  nothing until the client updates the subscription.
- **Latency test `-1`**: can mean the test target is blocked
  via that exit, not that the node is dead — set the node
  active and browse to verify.
- **Secrets in screenshots**: the admin panel shows the node
  UUID and subscription token in plain text. Anyone with the
  subscription link can use the node. Never share panel
  screenshots; rotate UUID/token in the panel if exposed,
  then update the subscription in clients.
- **Workplace upload blocks**: if a managed computer blocks
  uploading the zip, deploy from another network or fork
  edgetunnel and use Pages' Git integration instead.

## Limits and honest expectations

- Exit IP is a shared ProxyIP relay (measured trust score
  ~76 vs ~89 for the dedicated primary exit). Country
  can change; do not use for banking or account registration.
- WebSocket transport carries TCP only — no UDP, so calls and
  games are out.
- Running a proxy on Cloudflare's free tier may violate their
  terms; the account/project can be terminated. That is exactly
  why this is line three, behind the self-hosted server and a
  commercial backup.
- The free domain is a subdomain under someone else's suffix;
  the provider can reclaim it or change rules. For anything
  commercial, buy a real domain (~$10/year) — it points at the
  same Cloudflare setup, the money buys ownership and trust,
  not a server.

## Measured results (2026-12-24, local broadband, daytime)

| Route | Real latency | Exit | Trust score |
|---|---|---|---|
| Self-hosted VLESS+REALITY (primary) | 60 ms | Dedicated IP | 89 |
| Cloudflare default route | 318 ms | Shared ProxyIP relay | — |
| Cloudflare preferred IP (best of 10) | 193 ms | Singapore ProxyIP relay | 76 |
