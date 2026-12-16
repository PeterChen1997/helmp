#!/usr/bin/env bash
# 全局快捷键「被别的 App 占着 → 对方退出后接管」回归检查。
#
# 用一个临时小程序（Carbon 独占注册 F19，像别的 App 占住用户的 F1 那样）先占住，再起一个隔离的 Helmp
# （F19 绑「剪贴板历史」），核对：占着时 Helmp 报「被占用」（不是假装注册成功）；占用方退出后几秒内
# Helmp 注册上；再从 HID 层按一下 F19，Helmp 真的收到。
#
# 前提：先 `bash script/bundle.sh release`；发 F19 要 Helmp.app 的辅助功能权限；屏幕不能锁着（锁屏时按键归登录窗口）。
# 用 F19 而不是 F1：不和正在运行的 Helmp（用户可能把截图设在 F1）抢键。数据目录、HOME 都是临时的。
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$root/target/release/Helmp.app"
[[ -d "$app" ]] || { echo "先运行 bash script/bundle.sh release" >&2; exit 1; }

work="$(mktemp -d)"
holder_pid=""
trap '[[ -n "$holder_pid" ]] && kill "$holder_pid" 2>/dev/null; rm -rf "$work"' EXIT
cat > "$work/holder.swift" <<'SWIFT'
import Carbon
import AppKit
NSApplication.shared.setActivationPolicy(.prohibited)
var ref: EventHotKeyRef?
// F19（kVK_F19 = 80），无修饰键，独占。
let status = RegisterEventHotKey(80, 0, EventHotKeyID(signature: 0x686f6c64, id: 1),
                                 GetApplicationEventTarget(), UInt32(kEventHotKeyExclusive), &ref)
print("holder status=\(status)"); fflush(stdout)
NSApplication.shared.run()
SWIFT
swiftc -O "$work/holder.swift" -o "$work/holder" 2>/dev/null
mkdir -p "$work/d" "$work/h"
cat > "$work/d/config.json" <<'JSON'
{ "onboarding_done": true, "clipboard": { "enabled": true },
  "general": { "hotkey": "ctrl-alt-cmd-shift-f12" },
  "extensions": { "clipboard": { "hotkey": "f19" } } }
JSON

"$work/holder" > "$work/holder.log" 2>&1 &
holder_pid=$!
# 新编出来的程序第一次启动要过 Gatekeeper 扫描，可能超过 1 秒。
for _ in $(seq 1 20); do [[ -s "$work/holder.log" ]] && break; sleep 0.25; done
grep -q "status=0" "$work/holder.log" || { echo "占键程序没占上 F19：$(cat "$work/holder.log")"; exit 1; }

# 自检启动约 4 秒后打印一次占着时的状态；第 8 秒杀掉占键程序；再过约 6 秒（两轮 3 秒重试）按一下 F19，看接管。
open -n --stdout "$work/out.log" --stderr "$work/out.log" \
  --env HELMP_DATA_DIR="$work/d" --env HOME="$work/h" --env HELMP_DRY_RUN=1 --env HELMP_TELEMETRY=0 \
  --env HELMP_TRACE=1 --env HELMP_SELF_TEST=1 \
  --env "HELMP_SELF_TEST_KEYS=wait:10 hid-vk:80 wait:1" "$app"
sleep 8
kill "$holder_pid"; holder_pid=""
for _ in $(seq 1 30); do grep -aq "hid-vk:80" "$work/out.log" 2>/dev/null && break; sleep 1; done
sleep 2

failed=0
first="$(grep -a "self-test hotkeys" "$work/out.log" | tail -1 || true)"
if [[ "$first" =~ clipboard=-\(Unavailable ]]; then echo "通过 占着时报被占用：${first%% screenshot-capture*}"
else echo "失败 占着时应报被占用：${first:-（没有输出）}"; failed=1; fi
after="$(grep -a "self-test hid-vk:80" "$work/out.log" | tail -1 || true)"
if [[ "$after" =~ clipboard=F19\  ]]; then echo "通过 对方退出后接管：${after%% screenshot-capture*}"
else echo "失败 对方退出后应接管：${after:-（没有输出）}"; failed=1; fi
if grep -aq 'hotkey Scope("clipboard")' "$work/out.log"; then echo "通过 按 F19 触发了剪贴板历史"
else echo "失败 按 F19 没有触发（屏幕锁着？没有辅助功能权限？）"; failed=1; fi
if [[ "$failed" != 0 ]]; then echo "--- 日志 ---"; grep -a "self-test\|hotkey\|helmp:" "$work/out.log" | tail -20; fi
exit "$failed"
