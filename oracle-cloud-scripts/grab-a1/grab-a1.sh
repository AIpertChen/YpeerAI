#!/usr/bin/env bash
# Oracle A1 容量守候脚本（Phoenix / Always Free）
# 只做一件事：在家区轮换可用域，低频重试创建 VM.Standard.A1.Flex，
# 成功即停；非容量错误立即停，不无限刷。
# 前提：~/.oci/config 已配好（账号开通后由 Muse 陪你生成 API 密钥再填）。
set -u

# ---- 必填（账号开通后填，见 README）----
TENANCY_OCID="${TENANCY_OCID:-}"        # 租户 OCID，同时作根区间
SUBNET_OCID="${SUBNET_OCID:-}"          # 公共子网 OCID
IMAGE_OCID="${IMAGE_OCID:-}"            # Ubuntu 24.04 ARM64 镜像 OCID（Phoenix）
SSH_PUBKEY_FILE="${SSH_PUBKEY_FILE:-$HOME/.ssh/oracle_phoenix_ed25519.pub}"

# ---- 可调（默认值已按免费护栏定好）----
DISPLAY_NAME="${DISPLAY_NAME:-phx-a1}"
BOOT_GB="${BOOT_GB:-100}"               # 200GB 免费总额内；最小 47
SLEEP_BASE="${SLEEP_BASE:-180}"         # 每轮间隔秒：3 分钟（低频，防限流）
SLEEP_429="${SLEEP_429:-900}"           # 被限流后退避 15 分钟
MAX_ROUNDS="${MAX_ROUNDS:-0}"           # 0=不限轮次（靠你手动停）；>0 为上限
ALLOW_SMALL="${ALLOW_SMALL:-0}"         # 1=连续失败 N 轮后降到 1核6G 先占位
SMALL_AFTER="${SMALL_AFTER:-20}"        # 降规格的轮次阈值
DRY_RUN="${DRY_RUN:-0}"                 # 1=只打印将执行的命令，不真创建
LOG_FILE="${LOG_FILE:-./grab-a1.log}"
OK_FILE="${OK_FILE:-./grab-a1.ok}"

log(){ printf '%s %s\n' "$(date '+%F %T %Z')" "$*" | tee -a "$LOG_FILE"; }
die(){ log "STOP: $*"; exit 1; }

command -v oci >/dev/null 2>&1 || die "找不到 oci CLI，先按 README 安装"
[ -n "$TENANCY_OCID" ] || die "TENANCY_OCID 未填"
[ -n "$SUBNET_OCID" ]  || die "SUBNET_OCID 未填"
[ -n "$IMAGE_OCID" ]   || die "IMAGE_OCID 未填"
[ -f "$SSH_PUBKEY_FILE" ] || die "SSH 公钥文件不存在: $SSH_PUBKEY_FILE"
[ -f "$OK_FILE" ] && die "已存在 $OK_FILE（上次已抢到），确认后手动删除再跑"

# ---- 开跑前检查 1：配额（配额为 0 时重试无用）----
log "检查 A1 配额（standard-a1-core-count）..."
AD_LIST=$(oci iam availability-domain list --compartment-id "$TENANCY_OCID" \
  --query 'data[].name' --raw-output 2>&1) || die "列可用域失败（多半是 ~/.oci/config 没配好）: $AD_LIST"
# --raw-output 对数组输出 JSON；用 python 解析，避免依赖 jq
ADS=$(printf '%s' "$AD_LIST" | python3 -c 'import sys,json; print("\n".join(json.load(sys.stdin)))' 2>/dev/null)
[ -n "$ADS" ] || die "没解析到可用域，原始输出: $AD_LIST"
log "可用域: $(printf '%s' "$ADS" | tr '\n' ' ')"

FIRST_AD=$(printf '%s\n' "$ADS" | head -n1)
QUOTA=$(oci limits resource-availability get --compartment-id "$TENANCY_OCID" \
  --service-name compute --limit-name standard-a1-core-count \
  --availability-domain "$FIRST_AD" --query 'data.{available:available,used:used}' 2>&1) \
  || log "配额查询失败（不阻断，继续）: $QUOTA"
log "配额($FIRST_AD): $QUOTA"
case "$QUOTA" in
  *'"available": 0'*|*'"available":0'*)
    die "A1 可用配额为 0：可能已有实例占用或限额未开通，重试无用，先查控制台 Limits" ;;
esac

# ---- 开跑前检查 2：已存在同名实例则停（防重复创建）----
EXIST=$(oci compute instance list --compartment-id "$TENANCY_OCID" \
  --display-name "$DISPLAY_NAME" --query 'data[].{id:id,st:"lifecycle-state"}' 2>&1) || true
case "$EXIST" in *RUNNING*|*PROVISIONING*|*STARTING*) die "已存在同名运行中实例: $EXIST" ;; esac

launch_once(){ # $1=AD $2=OCPU $3=GB ; 返回 0 成功 / 1 容量不足 / 2 限流 / 3 其他错误
  local ad="$1" ocpu="$2" gb="$3" out rc
  if [ "$DRY_RUN" = "1" ]; then
    log "[DRY_RUN] oci compute instance launch AD=$ad ${ocpu}核/${gb}G boot=${BOOT_GB}GB name=$DISPLAY_NAME"
    return 1
  fi
  out=$(oci compute instance launch \
    --compartment-id "$TENANCY_OCID" \
    --availability-domain "$ad" \
    --display-name "$DISPLAY_NAME" \
    --shape "VM.Standard.A1.Flex" \
    --shape-config "{\"ocpus\":$ocpu,\"memoryInGBs\":$gb}" \
    --image-id "$IMAGE_OCID" \
    --subnet-id "$SUBNET_OCID" \
    --assign-public-ip true \
    --boot-volume-size-in-gbs "$BOOT_GB" \
    --ssh-authorized-keys-file "$SSH_PUBKEY_FILE" \
    --query 'data.{id:id,st:"lifecycle-state"}' 2>&1); rc=$?
  if [ $rc -eq 0 ]; then
    log "SUCCESS AD=$ad ${ocpu}核/${gb}G -> $out"
    printf '%s\n' "$out" > "$OK_FILE"
    return 0
  fi
  case "$out" in
    *[Oo]ut\ of\ host\ capacity*|*OutOfHostCapacity*|*capacity*)
      log "容量不足 AD=$ad ${ocpu}核/${gb}G"; return 1 ;;
    *TooManyRequests*|*429*|*rate*limit*)
      log "被限流 AD=$ad: $(printf '%s' "$out" | head -c 300)"; return 2 ;;
    *)
      log "非容量错误 AD=$ad: $(printf '%s' "$out" | head -c 500)"; return 3 ;;
  esac
}

round=0
while :; do
  round=$((round+1))
  if [ "$MAX_ROUNDS" -gt 0 ] && [ "$round" -gt "$MAX_ROUNDS" ]; then
    die "达到 MAX_ROUNDS=$MAX_ROUNDS 仍未抢到，停下复盘（考虑 PAYG 或继续等）"
  fi
  ocpu=2; gb=12
  if [ "$ALLOW_SMALL" = "1" ] && [ "$round" -gt "$SMALL_AFTER" ]; then ocpu=1; gb=6; fi
  log "第 $round 轮：目标 ${ocpu}核/${gb}G"
  rate_limited=0
  for ad in $ADS; do
    launch_once "$ad" "$ocpu" "$gb"; rc=$?
    [ $rc -eq 0 ] && { log "抢到了。下一步：查公网IP -> 跑 docker-setup.sh -> 部署 stack。"; exit 0; }
    [ $rc -eq 2 ] && rate_limited=1
    [ $rc -eq 3 ] && die "出现非容量错误，停下看日志，不要继续刷"
  done
  if [ "$rate_limited" = "1" ]; then
    log "本轮被限流，退避 ${SLEEP_429}s"; sleep "$SLEEP_429"
  else
    # 抖动 ±30s，避免整点扎堆
    jitter=$((RANDOM % 61 - 30)); s=$((SLEEP_BASE + jitter)); [ "$s" -lt 60 ] && s=60
    log "本轮无容量，${s}s 后下一轮"; sleep "$s"
  fi
done
