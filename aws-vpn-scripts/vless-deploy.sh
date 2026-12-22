#!/usr/bin/env bash
# AWS EC2 一键部署：Xray VLESS + REALITY（TCP 443，无需域名/证书）
# 用法：SSH / EC2 Instance Connect 登录实例后运行  bash aws-vless-deploy.sh
# 前置：安全组放行 TCP 443（0.0.0.0/0）和 SSH 22
# v2（2026-12-17）：修复新版 Xray x25519 输出格式解析；加 swap；参数持久化，
# 绑弹性 IP 后可用 ~/vless/show-link.sh 按当前 IP 重新生成导入链接。
# v3（2026-12-18 迁移版）：内置 BBR+fq 持久化（治长途高延迟线路吞吐，YouTube 类流量受益）；
# 节点名可用 NODE_NAME 指定（新加坡 aws-sg / 东京 aws-tokyo），默认 aws-vless。
# 用法示例：NODE_NAME=aws-sg bash aws-vless-deploy-v3.sh
# v3.1（2026-12-18 上午）：默认 SNI/DEST 改为 www.microsoft.com。悉尼机实测：公司网络下
# gateway.icloud.com 的连接未到达服务器（手机同节点正常、电脑真连接 -1），微软域名在
# 企业网络中被拦概率低得多。新加坡建机沿用此默认，避免把同一问题带过去。
# 注意：本脚本在已有 params.env 的机器上重跑会复用旧参数（含旧 SNI）；在现机改 SNI
# 须同步改 params.env 与 config.json 的 dest/serverNames 并重启容器，不要只改本文件默认值。
set -euo pipefail

SNI="${SNI:-www.microsoft.com}"
DEST="${DEST:-www.microsoft.com:443}"
PORT="${PORT:-443}"
NODE_NAME="${NODE_NAME:-aws-vless}"
WORKDIR="$HOME/vless"
mkdir -p "$WORKDIR"
cd "$WORKDIR"

echo "== swap（1 GiB 内存防装包被杀）=="
if [ ! -f /swapfile ] && [ "$(free -m | awk '/^Swap:/{print $2}')" -lt 512 ]; then
  sudo fallocate -l 2G /swapfile || sudo dd if=/dev/zero of=/swapfile bs=1M count=2048
  sudo chmod 600 /swapfile
  sudo mkswap /swapfile >/dev/null
  sudo swapon /swapfile
  grep -q '^/swapfile' /etc/fstab || echo '/swapfile none swap sw 0 0' | sudo tee -a /etc/fstab >/dev/null
  echo "swap 已启用：2 GiB"
else
  echo "已有 swap 或无需添加，跳过"
fi

echo "== BBR + fq（长途线路吞吐优化，持久化）=="
# sysctl 持久化：重启后仍生效
sudo tee /etc/sysctl.d/99-bbr.conf >/dev/null <<'SYSCTL'
net.core.default_qdisc = fq
net.ipv4.tcp_congestion_control = bbr
SYSCTL
sudo sysctl -p /etc/sysctl.d/99-bbr.conf >/dev/null 2>&1 || true
# 当前网卡队列立即切 fq（默认路由网卡），失败不阻断部署
IFACE="$(ip route show default 2>/dev/null | awk '{print $5; exit}')"
if [ -n "${IFACE:-}" ]; then
  sudo tc qdisc replace dev "$IFACE" root fq 2>/dev/null || true
fi
# 开机自动切 fq 的 systemd 服务（网卡名开机时再探测，不写死；用独立脚本避开 systemd 转义坑）
sudo tee /usr/local/sbin/tc-fq.sh >/dev/null <<'TCSH'
#!/bin/sh
IFACE=$(ip route show default | awk '{print $5; exit}')
[ -n "$IFACE" ] && tc qdisc replace dev "$IFACE" root fq || true
TCSH
sudo chmod +x /usr/local/sbin/tc-fq.sh
sudo tee /etc/systemd/system/tc-fq.service >/dev/null <<'UNIT'
[Unit]
Description=Set fq qdisc on default interface for BBR
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/tc-fq.sh
RemainAfterExit=yes

[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl daemon-reload 2>/dev/null || true
sudo systemctl enable tc-fq.service >/dev/null 2>&1 || true
CC="$(sysctl -n net.ipv4.tcp_congestion_control 2>/dev/null || echo unknown)"
echo "拥塞控制算法：${CC}（应为 bbr；新连接才生效，客户端需断开重连）"
if [ "$CC" != "bbr" ]; then
  echo "警告：BBR 未生效（内核可能不支持），部署继续，部署后把本行截图发给 Muse"
fi

echo "== 安装 Docker =="
if ! command -v docker >/dev/null 2>&1; then
  curl -fsSL https://get.docker.com | sudo sh
  sudo usermod -aG docker "$USER" || true
fi
sudo systemctl enable --now docker

echo "== 拉取 Xray 镜像 =="
sudo docker pull ghcr.io/xtls/xray-core:latest

# 解析 x25519 输出：兼容三种格式
#   旧版:  "Private key: X" / "Public key: Y"
#   中间版:"PrivateKey: X"  / "Password: Y"
#   新版:  "PrivateKey: X"  / "Password (PublicKey): Y"（另有 Hash32 行，忽略）
parse_x25519() {
  awk -F':[[:space:]]*' '
    /^Private ?[Kk]ey/           { p = $2 }
    /^(Public ?[Kk]ey|Password)/ { q = $2 }
    END {
      gsub(/[[:space:]\r]/, "", p); gsub(/[[:space:]\r]/, "", q)
      print p " " q
    }'
}

echo "== 生成/复用密钥与 UUID =="
if [ -f "$WORKDIR/params.env" ] && [ "${FORCE:-0}" != "1" ]; then
  # shellcheck disable=SC1091
  . "$WORKDIR/params.env"
  echo "复用已有参数（重跑不会让已导入的客户端失效；想换新密钥用 FORCE=1 重跑）"
else
  KEYS=$(sudo docker run --rm ghcr.io/xtls/xray-core:latest x25519)
  PAIR=$(printf '%s\n' "$KEYS" | parse_x25519)
  PRIVATE_KEY=${PAIR% *}
  PUBLIC_KEY=${PAIR#* }
  if [ "${#PRIVATE_KEY}" -ne 43 ] || [ "${#PUBLIC_KEY}" -ne 43 ]; then
    echo "密钥解析失败（私钥 ${#PRIVATE_KEY} 字符 / 公钥 ${#PUBLIC_KEY} 字符，应各 43）。"
    echo "xray x25519 原始输出如下，把它截图发给 Muse："
    printf '%s\n' "$KEYS"
    exit 1
  fi
  UUID=$(cat /proc/sys/kernel/random/uuid)
  SHORT_ID=$(openssl rand -hex 8)
  cat > "$WORKDIR/params.env" <<EOF2
PRIVATE_KEY=${PRIVATE_KEY}
PUBLIC_KEY=${PUBLIC_KEY}
UUID=${UUID}
SHORT_ID=${SHORT_ID}
SNI=${SNI}
PORT=${PORT}
NODE_NAME=${NODE_NAME}
EOF2
  chmod 600 "$WORKDIR/params.env"
fi

echo "== 写配置 =="
cat > config.json <<EOF
{
  "log": { "loglevel": "warning" },
  "inbounds": [
    {
      "port": ${PORT},
      "protocol": "vless",
      "settings": {
        "clients": [
          { "id": "${UUID}", "flow": "xtls-rprx-vision" }
        ],
        "decryption": "none"
      },
      "streamSettings": {
        "network": "tcp",
        "security": "reality",
        "realitySettings": {
          "show": false,
          "dest": "${DEST}",
          "xver": 0,
          "serverNames": ["${SNI}"],
          "privateKey": "${PRIVATE_KEY}",
          "shortIds": ["${SHORT_ID}"]
        }
      },
      "sniffing": { "enabled": true, "destOverride": ["http", "tls", "quic"] }
    }
  ],
  "outbounds": [
    { "protocol": "freedom", "tag": "direct" },
    { "protocol": "blackhole", "tag": "block" }
  ]
}
EOF

cat > docker-compose.yml <<'EOF'
services:
  xray:
    image: ghcr.io/xtls/xray-core:latest
    container_name: xray
    user: "0:0"
    restart: unless-stopped
    network_mode: host
    volumes:
      - ./config.json:/etc/xray/config.json:ro
    command: ["run", "-c", "/etc/xray/config.json"]
EOF

# show-link.sh：按当前公网 IP 重新生成导入链接（绑弹性 IP / IP 变化后跑它即可，不用重部署）
cat > show-link.sh <<'EOS'
#!/usr/bin/env bash
set -euo pipefail
cd "$HOME/vless"
. ./params.env
PUBLIC_IP=$(curl -s --max-time 10 https://checkip.amazonaws.com || curl -s --max-time 10 https://api.ipify.org)
LINK="vless://${UUID}@${PUBLIC_IP}:${PORT}?encryption=none&flow=xtls-rprx-vision&security=reality&sni=${SNI}&fp=chrome&pbk=${PUBLIC_KEY}&sid=${SHORT_ID}&type=tcp&headerType=none#${NODE_NAME:-aws-vless}"
echo "$LINK" > client-link.txt
echo "服务器 IP: ${PUBLIC_IP}"
echo "导入链接："
echo "$LINK"
if command -v qrencode >/dev/null 2>&1; then
  echo "扫码导入（用另一台设备扫）："
  qrencode -t ANSIUTF8 "$LINK"
fi
EOS
chmod +x show-link.sh

echo "== 校验并启动 =="
sudo docker run --rm -v "$WORKDIR/config.json:/etc/xray/config.json:ro" ghcr.io/xtls/xray-core:latest run -test -c /etc/xray/config.json
if sudo docker compose version >/dev/null 2>&1; then
  sudo docker compose up -d
else
  sudo docker-compose up -d
fi
sleep 2

echo "== 自检 =="
sudo docker ps --filter name=xray --format '容器: {{.Names}} {{.Status}}'
if sudo ss -tlnp 2>/dev/null | grep -q ":${PORT} "; then
  echo "端口 ${PORT} 已在监听 ✓"
else
  echo "警告：端口 ${PORT} 未监听，看日志：sudo docker logs xray --tail 30"
fi
sudo docker logs xray --tail 5 2>&1 | sed 's/^/日志: /' || true

command -v qrencode >/dev/null 2>&1 || { sudo apt-get update -qq >/dev/null 2>&1 && sudo apt-get install -y -qq qrencode >/dev/null 2>&1 || true; }

echo
echo "== 部署完成 =="
bash show-link.sh
echo
echo "常用命令："
echo "  重新看链接（绑弹性 IP 后必跑）: bash ~/vless/show-link.sh"
echo "  看日志: sudo docker logs xray --tail 30"
echo "  重启服务: cd ~/vless && sudo docker compose restart"
