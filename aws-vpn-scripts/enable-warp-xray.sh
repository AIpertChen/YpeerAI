#!/usr/bin/env bash
# Xray 版 WARP 分流启用（AWS 悉尼 VLESS 专用）
# 适用：VLESS 已跑通、Muse 能聊，但 Claude/ChatGPT 被 AWS 数据中心 IP 拦时。
# 原理：起 warp-wireproxy（用户态 WARP，SOCKS5 127.0.0.1:1080），
#       Xray 按域名把 AI 域名走 WARP 出口（悉尼预期 loc=AU），其余直出。
# 用法：bash enable-warp-xray.sh   （在 ~/vless 部署过的同一台机器上）
# 停用：bash disable-warp-xray.sh
set -euo pipefail
cd "$HOME/vless"
[ -f params.env ] || { echo "找不到 ~/vless/params.env，先跑 aws-vless-deploy.sh"; exit 1; }
[ -f config.json ] || { echo "找不到 ~/vless/config.json，先跑 aws-vless-deploy.sh"; exit 1; }

echo "== 备份当前配置 =="
cp -a config.json "config.json.bak-$(date +%Y%m%d%H%M%S)"
cp -a config.json config.direct.json

echo "== 启动 warp-wireproxy（SOCKS5 127.0.0.1:1080）=="
cat > docker-compose.warp.yml <<'EOF'
services:
  warp-wireproxy:
    image: earcandy/warp-wireproxy:latest
    container_name: warp-wireproxy
    restart: unless-stopped
    ports:
      - "127.0.0.1:1080:1080"
      - "127.0.0.1:8080:8080"
    volumes:
      - warp-state:/var/lib/warp-wireproxy
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
volumes:
  warp-state:
EOF
sudo docker compose -f docker-compose.warp.yml up -d warp-wireproxy

echo "== 等 WARP 就绪并验证出口 =="
ok=0
for i in $(seq 1 30); do
  if curl -s --max-time 8 --socks5-hostname 127.0.0.1:1080 https://www.cloudflare.com/cdn-cgi/trace -o /tmp/warp-trace.txt 2>/dev/null \
     && grep -q '^warp=on' /tmp/warp-trace.txt; then ok=1; break; fi
  sleep 2
done
if [ "$ok" != "1" ]; then
  echo "WARP 未就绪（30 次重试内 warp!=on）。日志：sudo docker logs warp-wireproxy --tail 30"
  echo "配置未改动，Xray 仍直出。稍后重跑本脚本即可（WARP 注册状态已保留在 warp-state 卷）。"
  exit 1
fi
echo "WARP 出口验证："
grep -E '^(ip|loc|warp)=' /tmp/warp-trace.txt || true
echo "（悉尼预期 loc=AU；澳大利亚在 Claude/ChatGPT 支持名单内。loc 若为其他支持地区也可继续实测。）"

echo "== 生成带分流的 Xray 配置 =="
python3 - <<'PY'
import json
with open('config.direct.json') as f:
    cfg = json.load(f)
# 确保 sniffing 开启（按域名分流依赖它）
for ib in cfg.get('inbounds', []):
    ib.setdefault('sniffing', {"enabled": True, "destOverride": ["http", "tls", "quic"]})
cfg['outbounds'] = [
    {"protocol": "freedom", "tag": "direct"},
    {"protocol": "socks", "tag": "warp",
     "settings": {"servers": [{"address": "127.0.0.1", "port": 1080}]}},
    {"protocol": "blackhole", "tag": "block"},
]
ai_domains = [
    "claude.ai", "claude.com", "anthropic.com", "claudeusercontent.com",
    "chatgpt.com", "openai.com", "oaistatic.com", "oaiusercontent.com",
    "challenges.cloudflare.com", "workos.com", "workoscdn.com", "stripe.com",
    "statsig.com", "statsigapi.net", "oaistatsig.com", "sentry.io",
    "intercom.io", "intercomcdn.com", "datadoghq.com",
]
cfg['routing'] = {
    "domainStrategy": "AsIs",
    "rules": [
        {"type": "field",
         "domain": ["domain:" + d for d in ai_domains],
         "outboundTag": "warp"},
    ],
}
with open('config.json', 'w') as f:
    json.dump(cfg, f, indent=2)
print("config.json 已生成：AI 域名 -> warp，其余 -> direct")
PY

echo "== 校验并重启 Xray =="
if ! sudo docker run --rm -v "$HOME/vless/config.json:/etc/xray/config.json:ro" ghcr.io/xtls/xray-core:latest run -test -c /etc/xray/config.json; then
  echo "配置校验失败，已恢复直出配置。"
  cp -a config.direct.json config.json
  exit 1
fi
sudo docker compose up -d xray 2>/dev/null || sudo docker compose restart xray
sleep 2
if sudo ss -tlnp 2>/dev/null | grep -q ':443 '; then
  echo "端口 443 已在监听 ✓（WARP 分流已启用）"
else
  echo "警告：443 未监听，看日志：sudo docker logs xray --tail 30"
fi
echo "下一步：在客户端实测 claude.ai / chatgpt.com 登录；更差就跑 bash disable-warp-xray.sh 回直出。"
echo "注：ChatGPT Voice 用 UDP 直连 IP，域名分流覆盖不了，纯聊天不受影响。"
