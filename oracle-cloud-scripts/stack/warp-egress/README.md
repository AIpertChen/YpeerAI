# AI 出口备选：WARP 分流（Claude / ChatGPT）

部署顺序（重要）：**先直出实测，再决定要不要启用本目录。**

1. 机器开通、wg-easy 跑通后，先用 Oracle Phoenix 的公网 IP 直出，
   在手机/电脑上打开 claude.ai 和 chatgpt.com 登录测试。
   数据中心 IP 不是必然被拒：公开实测（Exitdial 2026-12，Oracle 法兰克福
   单次运行）对 ChatGPT 是 ok/challenge 两种结果都出现过，API 基本可用。
   你的 Phoenix 具体 IP 只能实测。
2. 若网页端出现人机验证循环 / 登录被拒，再启用 WARP 分流（本目录）。
   WARP 是“第二张彩票”：社区普遍用它绕数据中心 IP 拒绝，但也有
   2026-03 Cloudflare 社区报告 WARP 美国出口被 AI 站点拒绝的反例。
   启用后若更差，运行 disable.sh 回到直出。
3. 住宅 IP：免费且靠谱的基本没有（P2P 共享/劫持设备网络不用）。
   真住宅只有海外亲友设备做 Tailscale 出口节点一条免费路；
   付费按量住宅代理是最后手段，只分流 AI 域名时月耗很小。

## 架构

```
手机/电脑 ─WireGuard─▶ wg-easy ─▶ Docker bridge ─▶ nftables TPROXY ─▶ sing-box
                                                              │ 按域名(SNI)分流
                                          AI 域名 ─▶ SOCKS5 127.0.0.1:1080 (warp-wireproxy) ─▶ WARP 美国出口
                                          其余流量 ─▶ 直出 Oracle 公网 IP
```

为什么用 sing-box 按域名分流、不用 dnsmasq+nftset 按 IP 分流：
Claude/ChatGPT 都在 Cloudflare 后面，解析 IP 是共享 anycast 地址且
TTL 短，按 IP 分流会误伤同 IP 的其他站点、且客户端用 DoH 时会
静默泄漏直出。SNI 分流按主机名走，不受 CDN IP 轮换影响，
DoH 客户端也拦得住。WARP 挂了时 AI 连接直接报错（fail-closed），
不会悄悄改走直出。

为什么 WARP 用 warp-wireproxy 容器、不用官方 warp-cli：
官方 warp-cli 支持 Ubuntu 24.04 ARM64，但官方最低要求 3 vCPU，
我们的 A1 是 2 OCPU，低于规格（是否硬拦截未验证）。
warp-wireproxy 是用户态实现，无 TUN、无 NET_ADMIN、不碰路由表，
ARM64 已验证，和 wg-easy 共存最省心。代价：注册走 Cloudflare
非官方接口（与 wgcf 同类风险），WARP 的 WireGuard 路径长期
存续无官方保证。官方路径备选：装 cloudflare-warp 后
`warp-cli mode proxy`（SOCKS 40000），把 sing-box.json 里
warp 出站的 server_port 改为 40000 即可，其余不变。

## 域名清单（sing-box.json 已内置，后缀级）

- Claude：claude.ai、claude.com、anthropic.com、claudeusercontent.com
  （覆盖 platform.claude.com 的 OAuth 令牌刷新、downloads、MCP 连接器等；
  依据 Anthropic 官方企业网络配置表）
- ChatGPT：chatgpt.com、openai.com、oaistatic.com、oaiusercontent.com
  （oaiusercontent.com 是文件上传/生成文件，官方点名）
- 共用：challenges.cloudflare.com（人机验证，必须与主站同出口）
- 登录/支付条件组：workos.com、workoscdn.com、stripe.com
- 遥测组（同出口避免混合出口 IP 关联，社区推测、非官方证实）：
  statsig.com、statsigapi.net、oaistatsig.com、sentry.io、
  intercom.io、intercomcdn.com、datadoghq.com

注意：ChatGPT Voice 用 UDP 3478 直连 IP，域名分流覆盖不了，
会走直出；纯聊天不受影响。若用 Google/Apple 第三方登录，
对应 IdP 域名需另行加入同出口（未默认加入，避免误伤）。

## 启用 / 停用 / 验证

```bash
# 1) 起 WARP 容器（在 stack 目录）
docker compose -f docker-compose.yml -f warp-egress/docker-compose.warp.yml up -d warp-wireproxy
# 2) 装 sing-box arm64（官方包管理器指南）
#    https://sing-box.sagernet.org/installation/package-manager/
# 3) 启用分流（自动检测 wg-easy 的 bridge 网卡，加载前先做配置校验）
sudo warp-egress/enable.sh
# 4) 验证
warp-egress/verify.sh
# 停用（回到直出）
sudo warp-egress/disable.sh
```

部署时必须在机器上确认的未知项：
- wg-easy 的 bridge 网卡名（enable.sh 自动检测 br-<netid>，失败回退 docker0，
  请看脚本输出的 Using bridge interface 一行）
- sing-box 已装版本的配置语法（enable.sh 先跑 sing-box check，报错就停）
- WARP 从 Phoenix 出口的地区与信誉（verify.sh 看 loc=US 与 warp=on，
  再从客户端实测登录）

## 地区与延迟预期

- 美国出口在 OpenAI 与 Anthropic 官方支持名单内；中国大陆/香港/澳门不在。
  两家官方文本指向的封号风险是“不支持地区使用/支付地区不符”，
  数据中心 IP 的典型后果是验证码/登录循环（可用性问题）。
- Phoenix→武汉无可靠公开实测；综合社区数据预期 RTT 约 180–250ms，
  晚高峰可能更高。聊天类应用可接受（首字多约 0.2–0.4 秒），
  Voice 实时语音偏高。开通后在晚高峰与非高峰各测一轮 ping/mtr。

## 来源（2026-12-14 核查）

- Cloudflare WARP Linux 包仓库（ARM64、Ubuntu 24.04、3 vCPU 要求）：
  https://developers.cloudflare.com/cloudflare-one/team-and-resources/devices/cloudflare-one-client/download/linux-package-repository/
- warp-wireproxy（ARM64、用户态 SOCKS5）：https://hub.docker.com/r/earcandy/warp-wireproxy
- wgcf 状态与风险：https://github.com/ViRb3/wgcf
- Anthropic 官方网络配置表（经镜像核对）：https://www.chenboyuan.com/claude-code-doc-monitor/2026/07/20/claude-code/network-config.html
- OpenAI 官方网络建议：https://help.openai.com/en/articles/9247338-network-recommendations-for-chatgpt-errors-on-web-and-apps
- OpenAI 支持地区：https://help.openai.com/en/articles/7947663-chatgpt-and-openai-api-supported-countries-and-territories
- Anthropic 支持地区：https://www.anthropic.com/supported-countries
- 数据中心 IP 实测（单源、单次运行）：https://exitdial.com/docs/datacenter-ips
- WARP 被 AI 站点拒绝的反例：https://community.cloudflare.com/t/access-to-ai-services-chatgpt-claude-gemini-is-blocked-via-warp-zero-trust/908237
