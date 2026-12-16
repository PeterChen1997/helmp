#!/usr/bin/env bash
# App 切换条回归检查：用真实 HID 按键确认「单独按住 ⌥ → 弹出 → ⌥1 选第一个 → 松开收起」，
# 以及 ⌥ 加别的键（像 ⌥Space）的快速组合不会带出切换条。
#
# 装一个只提供切换条的临时插件（固定模式：访达、Safari、备忘录、终端，外加一个不存在的 App），
# 演练模式（HELMP_DRY_RUN=1）下选中的 App 不会真的打开。
#
# 前提：先 `bash script/bundle.sh release`，且 Helmp.app 已有辅助功能权限（监听和发按键都要用）。
# 会短暂唤起面板抢焦点约数秒；面板不是 key window 时绝不发键，没被切换条吞掉的键只会落进 Helmp 的搜索框。
# 数据目录、HOME 都是临时的，唤起快捷键改成一个用不到的组合，不和正在运行的 Helmp 抢 ⌥Space。
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$root/target/release/Helmp.app"
[[ -d "$app" ]] || { echo "先运行 bash script/bundle.sh release" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/d/plugins/dev.test.switcher" "$work/h"
cat > "$work/d/plugins/dev.test.switcher/plugin.json" <<'JSON'
{ "schemaVersion": 1, "id": "dev.test.switcher", "name": "Switcher Check", "version": "1.0.0", "author": "test",
  "switcher": { "source": "pinned", "apps": "Finder, Safari, 备忘录, com.apple.Terminal, Nope Not An App" } }
JSON
cat > "$work/d/config.json" <<'JSON'
{ "onboarding_done": true, "clipboard": { "enabled": false },
  "general": { "hotkey": "ctrl-alt-cmd-shift-f12" },
  "plugins": { "dev.test.switcher": { "enabled": true, "consent": ["switcher"] } } }
JSON

open -n -W --stdout "$work/out.log" --stderr "$work/out.log" \
  --env HELMP_SELF_TEST_KEY_WINDOW=1 --env HELMP_DATA_DIR="$work/d" --env HOME="$work/h" \
  --env HELMP_DRY_RUN=1 --env HELMP_TELEMETRY=0 \
  --env "HELMP_SELF_TEST=1" --env "HELMP_SELF_TEST_KEYS=wait:2 switcher-chord switcher-hold" "$app"

failed=0
check() { # 说明 行前缀 期望（正则）
  local line
  line="$(grep -a "self-test $2" "$work/out.log" | tail -1 || true)"
  if [[ "$line" =~ $3 ]]; then echo "通过 $1：$line"; else echo "失败 $1：${line:-（没有输出）}"; failed=1; fi
}
if grep -aq "不是 key window" "$work/out.log"; then
  echo "失败：面板没拿到焦点（测试期间请别点别处）"; grep -a "self-test" "$work/out.log" | tail -20; exit 1
fi
check "⌥ 加别的键不弹出" "switcher-chord held" 'visible=false listening=true'
check "按住 ⌥ 弹出" "switcher-hold held" 'visible=true listening=true apps=\[.+\] note=\["Nope Not An App"\]'
check "⌥1 选中第一个并收起" "switcher-hold pressed 1" 'visible=false .*picked=.* by=key'
check "松开后保持收起" "switcher-hold released" 'visible=false'
if [[ "$failed" != 0 ]]; then
  echo "--- 日志 ---"; grep -a "self-test\|switcher\|helmp:" "$work/out.log" | tail -30
fi
exit "$failed"
