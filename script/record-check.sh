#!/usr/bin/env bash
# 录屏清晰度回归检查：在已授权的 Helmp.app 里真的录 4 秒主屏左上角 800×500 pt（自检步骤 `record-real:4`），
# 用 ffprobe 核对：宽高是 Retina 实际像素（点数 × backingScaleFactor）、H.264 High（自己的编码器，不是 SCRecordingOutput 的 Main）。
#
# 前提：先 `bash script/bundle.sh release`；Helmp.app 有录屏权限；屏幕不能锁着；装了 ffprobe（brew install ffmpeg）。
# 单测进程没有录屏权限，所以只能这样在 App 里量。数据目录、HOME 都是临时的，录出来的文件在临时目录里，跑完删掉。
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$root/target/release/Helmp.app"
[[ -d "$app" ]] || { echo "先运行 bash script/bundle.sh release" >&2; exit 1; }
command -v ffprobe >/dev/null || { echo "需要 ffprobe（brew install ffmpeg）" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/d" "$work/h"
echo '{ "onboarding_done": true, "clipboard": { "enabled": false }, "general": { "hotkey": "ctrl-alt-cmd-shift-f12" } }' \
  > "$work/d/config.json"
scale="$(swift -e 'import AppKit; print(Int(NSScreen.main?.backingScaleFactor ?? 1))' 2>/dev/null || echo 2)"

open -n -W --stdout "$work/out.log" --stderr "$work/out.log" \
  --env HELMP_DATA_DIR="$work/d" --env HOME="$work/h" --env HELMP_DRY_RUN=1 --env HELMP_TELEMETRY=0 \
  --env HELMP_SNAPSHOT_DIR="$work" --env HELMP_SELF_TEST=1 --env "HELMP_SELF_TEST_KEYS=record-real:4" "$app"
grep -a "self-test record-real" "$work/out.log" || true
mp4="$work/record-real.mp4"
[[ -s "$mp4" ]] || { echo "失败：没录出文件"; grep -a "helmp:" "$work/out.log" | tail -10; exit 1; }

probe() { ffprobe -v error -select_streams v:0 -show_entries "stream=$1" -of default=nw=1:nk=1 "$mp4"; }
width="$(probe width)"; height="$(probe height)"; profile="$(probe profile)"
keyframe="$(ffprobe -v error -select_streams v:0 -show_entries frame=pict_type,pkt_size -of csv=p=0 "$mp4" \
  | awk -F, '$2 == "I" && !seen { print $1; seen = 1 }')"  # 不提前 exit：否则 ffprobe 吃 SIGPIPE，pipefail 下脚本静默退出
bitrate="$(ffprobe -v error -show_entries format=bit_rate -of default=nw=1:nk=1 "$mp4")"
echo "录出 ${width}x${height} ${profile} 平均 $((bitrate / 1000)) kbps，首个关键帧 $((keyframe / 1024)) KB（屏幕倍数 ${scale}）"

failed=0
if [[ "$width" == $((800 * scale)) && "$height" == $((500 * scale)) ]]; then echo "通过 按实际像素录制"
else echo "失败 应为 $((800 * scale))x$((500 * scale))"; failed=1; fi
if [[ "$profile" == "High" ]]; then echo "通过 H.264 High"; else echo "失败 应为 High，实际 $profile"; failed=1; fi
# 关键帧大小跟选区里的内容走（大片纯色就小），不做门槛；码率公式有单测（bitrate_follows_pixels_so_text_stays_sharp）。
# High 本身就说明走的是自己的编码器：原来 SCRecordingOutput 出的是 Main、约 0.3 Mbps。
echo "提示 清晰度请再用肉眼看一眼：放大文字边缘应干净、无振铃"
exit "$failed"
