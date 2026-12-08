#!/usr/bin/env bash
# 划词翻译回归检查：在真实 App 里选中文字后按翻译快捷键，核对原文就是这次选中的，而不是上一次的。
#
# 收词的是这里临时编译的小 App（SelectTarget）：窗口里一段选中的文字（AX 可读）。流程：
#   1. 选中 A → 翻译快捷键 → 表单原文应为 A；
#   2. SelectTarget 换成 B 并自己回到前台（面板失焦收起）→ 再按翻译快捷键 → 表单原文应为 B。
# 0.4.29 及以前第 2 步拿到的还是 A（表单按 id 沿用了上一次的）。
#
# 前提：先 `bash script/bundle.sh release`，且 Helmp.app 已有辅助功能权限（AX 取词要用）。
# 会短暂把 SelectTarget 和面板摆到前台约十几秒；测试期间请别用电脑。不碰系统剪贴板（AX 能读到，不会模拟 ⌘C）。
# 数据目录、HOME 都是临时的；配的模型指向一个连不上的本机端口，不会发出网络请求。
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="${HELMP_APP:-$root/target/release/Helmp.app}"
[[ -d "$app" ]] || { echo "先运行 bash script/bundle.sh release" >&2; exit 1; }

work="$(mktemp -d)"
target_app="$work/SelectTarget.app"
cleanup() {
  osascript -e 'tell application id "dev.helmp.select-target" to quit' >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

mkdir -p "$target_app/Contents/MacOS"
cat > "$work/target.swift" <<'SWIFT'
import AppKit
// 显示一段全选的文字；`switch` 文件出现后换成第二段、全选，并把自己摆回前台。
let args = CommandLine.arguments
let first = args[1], second = args[2], signal = args[3]
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 200, y: 200, width: 420, height: 140),
                      styleMask: [.titled], backing: .buffered, defer: false)
window.title = "Helmp translate-check target"
let view = NSTextView(frame: window.contentView!.bounds)
view.string = first
window.contentView!.addSubview(view)
window.makeKeyAndOrderFront(nil)
window.makeFirstResponder(view)
view.selectAll(nil)
app.activate(ignoringOtherApps: true)
Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { timer in
    guard FileManager.default.fileExists(atPath: signal) else { return }
    timer.invalidate()
    view.string = second
    view.selectAll(nil)
    app.activate(ignoringOtherApps: true)
    window.makeKeyAndOrderFront(nil)
}
app.run()
SWIFT
swiftc -O "$work/target.swift" -o "$target_app/Contents/MacOS/SelectTarget" 2>/dev/null
cat > "$target_app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.helmp.select-target</string>
<key>CFBundleExecutable</key><string>SelectTarget</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
PLIST

first="The quick brown fox jumps over the lazy dog"
second="今天下午三点在会议室讨论发布计划"
open -n "$target_app" --args "$first" "$second" "$work/switch"
sleep 2
# 新版 macOS 的「协作式激活」可能不让 App 自己抢前台，用 AppleScript 摆上来。
front() { osascript -e 'tell application id "dev.helmp.select-target" to activate' >/dev/null; }
front

mkdir -p "$work/d" "$work/h"
cat > "$work/d/config.json" <<'JSON'
{"clipboard":{"enabled":false},"onboarding_done":true,
 "models":[{"id":"check","name":"Check","kind":"ollama","base_url":"http://127.0.0.1:9","model":"none"}]}
JSON
# 自检开头会唤起面板（并预取 A）；第一次翻译快捷键之后等 6 秒，期间让 SelectTarget 换成 B 并抢回前台。
open -n --stdout "$work/out.log" --stderr "$work/out.log" \
  --env HELMP_SELF_TEST_KEY_WINDOW=1 --env HELMP_DATA_DIR="$work/d" --env HOME="$work/h" \
  --env HELMP_SELF_TEST=1 --env "HELMP_SELF_TEST_KEYS=hotkey:translate wait:1 wait:6 hotkey:translate wait:1" "$app"

for _ in $(seq 1 60); do
  grep -aq "self-test key wait:1" "$work/out.log" 2>/dev/null && break
  sleep 0.5
done
touch "$work/switch"
sleep 0.5
front
for _ in $(seq 1 60); do
  [[ "$(grep -ac "self-test key wait:1" "$work/out.log" 2>/dev/null)" -ge 2 ]] && break
  sleep 0.5
done
sleep 2

states="$(grep -a "self-test key wait:1" "$work/out.log" || true)"
first_state="$(sed -n 1p <<<"$states")"
second_state="$(sed -n 2p <<<"$states")"
echo "第一次：$first_state"
echo "第二次：$second_state"
failed=0
[[ "$first_state" == *"\"text\", \"$first\""* ]] || { echo "失败：第一次原文不是选中的 A"; failed=1; }
[[ "$second_state" == *"\"text\", \"$second\""* ]] || { echo "失败：第二次原文不是新选中的 B"; failed=1; }
[[ "$failed" == 0 ]] && echo "通过：两次翻译的原文都是当次选中的文字"
exit "$failed"
