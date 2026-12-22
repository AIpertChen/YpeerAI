#!/usr/bin/env bash
# 停用 Xray WARP 分流，恢复直出（WARP 容器保留，下次启用秒起）
set -euo pipefail
cd "$HOME/vless"
[ -f config.direct.json ] || { echo "找不到 config.direct.json（启用脚本的备份），未改动。"; exit 1; }
cp -a config.json "config.json.bak-$(date +%Y%m%d%H%M%S)"
cp -a config.direct.json config.json
sudo docker run --rm -v "$HOME/vless/config.json:/etc/xray/config.json:ro" ghcr.io/xtls/xray-core:latest run -test -c /etc/xray/config.json
sudo docker compose up -d xray 2>/dev/null || sudo docker compose restart xray
sleep 2
sudo ss -tlnp 2>/dev/null | grep -q ':443 ' && echo "已恢复直出，端口 443 已在监听 ✓" || echo "警告：443 未监听，看日志：sudo docker logs xray --tail 30"
echo "warp-wireproxy 容器仍在运行（不占流量时几乎不耗资源）；要彻底停：sudo docker compose -f docker-compose.warp.yml down"
