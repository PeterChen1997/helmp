#!/usr/bin/env bash
# 剪贴板回归检查：确认回车、双击的 ⌘V 落到原来的 App，以及关掉自动粘贴时双击仍会重新复制。
#
# 不碰用户的系统剪贴板：Helmp 用 HELMP_PASTEBOARD 换成一个私有的命名 pasteboard；收 ⌘V 的是这里临时编译的
# 一个小 App（PasteTarget），它只记下收到的按键和私有 pasteboard 里的内容，不读系统剪贴板、不真的粘贴。
#
# 前提：先 `bash script/bundle.sh release`，且 Helmp.app 已有辅助功能权限（发按键要用）。
# 会短暂把 PasteTarget 和面板摆到前台约数秒；测试期间请别用电脑：点了别的 App，面板会因失去焦点收起、
# 检查失败（Helmp 只把 ⌘V 发给面板还焦点的那个 App，等不到就报错，不会发给你点的 App）。
# 数据目录、HOME 都是临时的。
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$root/target/release/Helmp.app"
[[ -d "$app" ]] || { echo "先运行 bash script/bundle.sh release" >&2; exit 1; }

work="$(mktemp -d)"
target_app="$work/PasteTarget.app"
cleanup() {
  osascript -e 'tell application id "dev.helmp.paste-target" to quit' >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

mkdir -p "$target_app/Contents/MacOS"
cat > "$work/target.swift" <<'SWIFT'
import AppKit
// 只记录：收到的按键（带不带 ⌘）、⌘V 那一刻私有 pasteboard 里的文字、自己何时成为前台。⌘V 吞掉，不读系统剪贴板。
let log = CommandLine.arguments[1]
let board = NSPasteboard(name: NSPasteboard.Name(CommandLine.arguments[2]))
if CommandLine.arguments.count == 4 {
    let types = Set(board.types ?? [])
    let copied = board.string(forType: .string) == CommandLine.arguments[3]
    exit(copied && types.contains(.init("dev.helmp.clipboard-history")) &&
         !types.contains(.init("org.nspasteboard.TransientType")) ? 0 : 1)
}
func write(_ line: String) {
    let handle = FileHandle(forWritingAtPath: log)!
    handle.seekToEndOfFile()
    handle.write((line + "\n").data(using: .utf8)!)
    handle.closeFile()
}
FileManager.default.createFile(atPath: log, contents: nil)
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 200, y: 200, width: 360, height: 120),
                      styleMask: [.titled], backing: .buffered, defer: false)
window.title = "Helmp paste-check target"
NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: nil) { _ in
    write("active pid=\(getpid())")
}
NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
    let cmd = event.modifierFlags.contains(.command)
    write("key code=\(event.keyCode) cmd=\(cmd) key_window=\(NSApp.keyWindow != nil)")
    if cmd && event.keyCode == 9 {
        let files = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        write(files.isEmpty ? "pasted \(board.string(forType: .string) ?? "<none>")"
                            : "pasted files \(files.map(\.path).joined(separator: "|"))")
        return nil
    }
    return event
}
window.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)
app.run()
SWIFT
swiftc -module-cache-path "$work/swift-cache" -O "$work/target.swift" -o "$target_app/Contents/MacOS/PasteTarget"
cat > "$target_app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>dev.helmp.paste-target</string>
  <key>CFBundleExecutable</key><string>PasteTarget</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
PLIST

mkdir -p "$work/h"
echo '{"clipboard":{"enabled":true,"record_images":false,"auto_paste":true},"extensions":{"translate":{"enabled":false}},"onboarding_done":true,"general":{"language":"en"}}' > "$work/config.json"
now="$(($(date +%s) * 1000))"
sqlite3 "$work/fixture.sqlite" <<SQL
CREATE TABLE clips (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, content TEXT NOT NULL,
  hash TEXT NOT NULL UNIQUE, width INTEGER NOT NULL DEFAULT 0, height INTEGER NOT NULL DEFAULT 0,
  source_name TEXT, source_bundle TEXT, copied_at INTEGER NOT NULL, seq INTEGER NOT NULL, pinned INTEGER NOT NULL DEFAULT 0);
INSERT INTO clips (id, kind, content, hash, copied_at, seq, pinned) VALUES (1, 'text', 'pinned clip', 'h1', $((now - 3000)), 1, 1);
INSERT INTO clips (id, kind, content, hash, copied_at, seq) VALUES (2, 'text', 'older clip', 'h2', $((now - 2000)), 2);
INSERT INTO clips (id, kind, content, hash, copied_at, seq) VALUES (3, 'text', 'paste-check $$', 'h3', $((now - 1000)), 3);
SQL

# 文件条目：最近一条是两个真实存在的文件，粘贴出来必须是这两个文件，不是文字。
echo zip > "$work/backup.zip"
echo pdf > "$work/报告 终稿.pdf"
cp "$work/fixture.sqlite" "$work/files.sqlite"
sqlite3 "$work/files.sqlite" "INSERT INTO clips (id, kind, content, hash, copied_at, seq) VALUES (4, 'files', '$work/backup.zip' || char(10) || '$work/报告 终稿.pdf', 'h4', $now, 4);"

failed=0
trial=0
fixture="$work/fixture.sqlite"
check() { # 名字 copy 或 paste 期望文字 额外的 --env 参数……
  local name="$1" mode="$2" expect="$3"; shift 3
  trial=$((trial + 1))
  local board="helmp-paste-check-$$-$trial"
  local data="$work/d-$trial"
  mkdir -p "$data"
  cp "$work/config.json" "$data/config.json"
  cp "$fixture" "$data/clipboard.sqlite"
  # 每次都重新启动 PasteTarget，等它真的成为前台再启动 Helmp（重新激活一个已在运行的 App 可能迟到，
  # 迟到的激活会在面板开着时抢走焦点，面板随之收起）。
  osascript -e 'tell application id "dev.helmp.paste-target" to quit' >/dev/null 2>&1 || true
  sleep 0.5
  rm -f "$work/target.log" "$work/out.log"
  open -n "$target_app" --args "$work/target.log" "$board"
  for _ in $(seq 50); do grep -q "^active" "$work/target.log" 2>/dev/null && break; sleep 0.1; done
  grep -q "^active" "$work/target.log" || { echo "失败 ${name}：PasteTarget 没能成为前台 App"; failed=1; return; }
  sleep 0.5
  # -g：Helmp 在后台启动，唤起面板前的前台 App 就是 PasteTarget；面板收起后焦点要还给它。
  open -n -g -W --stdout "$work/out.log" --stderr "$work/out.log" \
    --env HELMP_SELF_TEST_KEY_WINDOW=1 --env HELMP_DATA_DIR="$data" --env HOME="$work/h" \
    --env HELMP_NO_WELCOME=1 --env HELMP_TRACE=1 --env HELMP_PASTEBOARD="$board" \
    --env HELMP_SELF_TEST=1 "$@" "$app"
  if [[ "$mode" == copy ]] &&
     "$target_app/Contents/MacOS/PasteTarget" "$work/target.log" "$board" "$expect" &&
     ! grep -Eq '^key code=(8|9) cmd=true' "$work/target.log"; then
    echo "通过 ${name}：已重新复制「${expect}」"
    return
  fi
  if [[ "$mode" == paste ]] && grep -Fxq "pasted $expect" "$work/target.log" &&
     ! grep -q '^key code=8 cmd=true' "$work/target.log"; then
    echo "通过 ${name}：⌘V 落到了唤起面板前的 App，粘贴的是「${expect}」"
  else
    echo "失败 ${name}：剪贴板内容或送到原 App 的按键不符合预期"; failed=1
    echo "--- PasteTarget"; cat "$work/target.log"
    echo "--- Helmp"; grep -aE "self-test|trace|失败|error" "$work/out.log" || true
  fi
}

# 回车粘贴默认选中的最近一条。双击另一条时应先触发面板的 ⌘C，再粘贴那一条。
check "回车" paste "paste-check $$" --env "HELMP_SELF_TEST_EXEC=cb "
check "双击" paste "older clip" --env HELMP_SELF_TEST_HOTKEY=clipboard --env HELMP_SELF_TEST_KEYS=dclick:200,244
check "双击只复制" copy "older clip" --env HELMP_SELF_TEST_HOTKEY=clipboard \
  --env HELMP_SELF_TEST_KEYS=dclick:200,244 --env HELMP_CLIPBOARD_AUTOPASTE=0
fixture="$work/files.sqlite"
check "文件回车" paste "files $work/backup.zip|$work/报告 终稿.pdf" --env "HELMP_SELF_TEST_EXEC=cb "
exit "$failed"
