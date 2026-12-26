# Changelog

All notable changes to Helmp are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). Each release is written in English first, then in Simplified Chinese.

所有值得注意的改动都记在这里，格式参照 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循[语义化版本](https://semver.org/lang/zh-CN/)。每个版本先写英文，再写简体中文。

## [Unreleased]

### Fixed

- Large files you copy now show up in the clipboard history. Files over 50 MB (one zip, or several files together) used to be dropped without a word, so pressing Return in the history pasted the previous item, usually text. The history only stores where files are, so their size no longer matters.
- Picking a file from the clipboard history whose original was moved, renamed or deleted no longer pastes nothing or a bare path. Helmp says which file is gone and leaves your clipboard as it was.

### 简体中文

#### 修复

- 复制大文件后，剪贴板历史里能找到它了。以前超过 50 MB 的文件（一个 zip，或几个文件加起来）会被悄悄丢掉，在历史里按回车贴出来的是上一条，通常是一段文字。历史里只记文件的位置，所以现在不再限制文件大小。
- 从剪贴板历史里选文件时，如果原文件已被移动、改名或删除，不会再贴出空内容或一段路径。Helmp 会说明是哪个文件不在了，剪贴板保持原样。

## [0.4.40] - 2026-12-24

### Fixed

- Launch at login no longer stops working after another copy of Helmp has been opened. macOS stores one path per app identifier and repoints it to whichever copy last checked the login item, so a copy that was later deleted left nothing to start at login. Now only the Helmp in your Applications folder checks it, and it restores its own path every time it starts.

### 简体中文

#### 修复

- 打开过另一份 Helmp 之后，「开机时自动启动」不会再失效。系统按 App 标识只记一个路径，哪一份最后查询过登录项，路径就指向哪一份；那一份被删掉后，开机就什么都不启动。现在只有「应用程序」文件夹里的 Helmp 会查询，并且每次启动都会把路径改回自己。

## [0.4.39] - 2026-12-17

### Fixed

- Plugin Center diagnostics now identify where an installation failed. Sentry records a fixed failure category and reports validation rejections as warnings.

### 简体中文

#### 修复

- 插件中心的安装诊断现在能区分失败阶段。Sentry 只记录固定的失败分类，校验拦截按警告上报。

## [0.4.38] - 2026-12-17

### Fixed

- Screen recordings are sharp again. They were already captured at full Retina resolution, but the system recorder Helmp used encoded them at a very low bitrate (about 0.3 Mbps), so text came out blurry. Helmp now encodes the video itself (H.264 High) at a bitrate that follows the size of the area, around 10 Mbps for an 800 × 500 pt area on a Retina screen.
- A global shortcut that another app had taken (for example F1 for Screenshot) now works once that app quits. Before, Helmp's registration silently "succeeded" while the other app held the key, so Settings showed no warning and the shortcut stayed dead even after the other app was gone. Now Settings says the shortcut is taken, and Helmp takes it over within a few seconds after the other app quits or lets it go.

### 简体中文

#### 修复

- 录屏不再发糊。画面本来就是按 Retina 实际像素录的，但之前用的系统录制组件码率很低（约 0.3 Mbps），文字边缘糊成一片。现在由 Helmp 自己编码（H.264 High），码率按选区大小算，Retina 屏上 800 × 500 pt 的选区约 10 Mbps。
- 被别的 App 占过的全局快捷键（比如截图设成 F1），在那个 App 退出后能恢复使用了。之前对方占着时 Helmp 的注册会「假装成功」，设置里不提示，对方退出后快捷键也一直不生效。现在设置里会说明被占用，对方退出或让出后几秒内 Helmp 自动接管。

## [0.4.37] - 2026-12-16

### Added

- App switcher for plugins (like Manico): hold ⌥ on its own for a moment and a numbered row of apps appears; keep holding and press a number or letter to switch to that app or open it, or click it. It can list running apps, your Dock or apps you pin. Quick chords such as ⌥Space never show it, and keys are only intercepted while it's on screen. Install "App Switcher" from the Plugin Center; plugin authors use the new `switcher` manifest field (see docs/plugins.md). Needs Accessibility permission.

### 简体中文

#### 新增

- 插件可以提供 App 切换条（类似 Manico）：单独按住 ⌥ 一会儿，弹出一排带编号的 App，按住不放再按数字或字母就切过去，没运行的会打开，也可以直接点。可以列正在运行的 App、程序坞里的 App 或你固定的 App。⌥Space 这类快速组合键不会带出它，只在它显示期间拦截按键。在插件中心安装「App 切换条」即可；插件作者用清单的新字段 `switcher`（见 docs/plugins.zh-CN.md）。需要辅助功能权限。

## [0.4.36] - 2026-12-15

### Added

- Plugins can mark a scheduled task or a theme `"hidden": true` to keep a surprise (a birthday note, a birthday theme) out of Settings. Hidden tasks still run, and hidden themes still switch on by date and show up in Settings › Appearance on their day.
- A plugin source can be trusted (Settings › Plugins › Plugin Sources, or `helmp plugins source add … --trust`). Plugins from a trusted source stay on after an automatic update changes their scripts or content, so whoever maintains the source only has to publish a new version. An update that asks for new permissions still waits for your review.

### Fixed

- Plugin notifications no longer go missing when macOS hasn't been asked yet. Turning on a plugin that sends notifications now asks for permission right away, while you're at the Mac. A notification held back for lack of permission is sent once you allow it, the same day, without running the script again.

### 简体中文

#### 新增

- 插件可以给定时任务或主题写 `"hidden": true`，让惊喜（生日那天的祝福、生日主题）不在设置里提前露面。隐藏的任务照常运行；隐藏的主题到日子照常换上，生效那天才会出现在「设置 › 外观」里。
- 插件源可以设为「信任它的更新」（设置 › 插件 › 插件源，或 `helmp plugins source add … --trust`）。从信任的源装的插件，自动更新换了脚本或内容后照常启用，维护这个源的人只要发新版本就行；新版本多要了权限，仍然停下来等你确认。

#### 修复

- 插件的通知不再因为还没问过系统权限而丢掉。启用会发通知的插件时，就当场请求通知权限（趁你在电脑前）。因为没权限没发出去的通知，你允许之后会补发，只补当天的，也不重跑脚本。

## [0.4.35] - 2026-12-14

### Fixed

- Pressing ⌘V no longer pastes something other than what you just copied. Opening the launcher used to send a ⌘C to apps that don't expose their selection (Chrome, Electron apps) so Translate could pick it up later; when the app was slow to respond, that copy replaced your clipboard for good. Opening the launcher no longer touches the clipboard, and the Translate shortcut restores it even when the app responds late.

### Changed

- In Chrome and Electron apps, opening the launcher first and then typing `fy ` no longer fills in the selected text. Use the Translate shortcut (<kbd>⌥⇧T</kbd> by default) for that.

### 简体中文

#### 修复

- ⌘V 贴出来的不再是别的内容。以前每次唤起启动器，都会向读不到选中文字的 App（Chrome、Electron 应用等）发一次 ⌘C，留给翻译用；App 反应慢时，你刚复制的内容就被换掉、不再还原。现在唤起启动器不碰剪贴板；翻译快捷键取词时，App 反应慢也会还原。

#### 改动

- 在 Chrome 和 Electron 应用里，先唤起启动器再输入 `fy `，不再自动带入选中的文字。要带入请用翻译快捷键（默认 <kbd>⌥⇧T</kbd>）。

## [0.4.34] - 2026-12-12

### Changed

- The selection highlight in the launcher is now one panel that glides between rows, and the panel resizes along a single curve when you enter or leave a scope with Tab / Esc (you can reverse it midway). Corner radii and animation timings are unified, and every animation honors "Reduce motion" in System Settings.
- Press Tab with an empty query or no results to list all extensions.
- File results that arrive late are appended at the end, so rows you are already looking at no longer jump.
- The clipboard history explains why it is empty, the Connect / Test buttons in Settings show that they are working, and the "Copied" toast after a screenshot fades out.

### Fixed

- After typing, the selection moves to the first row of the new results. Before, it could stay on a row from the previous query and Return might open the wrong item.
- Editing the source text in Translate cancels the request in flight, so an outdated translation no longer flashes in.
- In screenshot selection the pointer now changes with its position: a move cursor inside the selection, resize arrows on edges and corners, and a crosshair outside — even when Helmp is not the frontmost app.

### 简体中文

#### 改动

- 启动器的选中态改成一块底板在行间滑动；Tab / Esc 进出范围时面板宽高沿同一条曲线变化，中途可折返。圆角和动画时长统一，所有动画都遵守系统设置里的「减少动态效果」。
- 输入为空或没有结果时按 Tab，列出全部扩展。
- 晚到的文件结果追加在末尾，已经在看的行不再被挤走。
- 剪贴板历史为空时说明原因；设置里的「连接」「测试连接」按钮有等待反馈；截图后的「已复制」提示会淡出。

#### 修复

- 打字后选中项跟到新结果的第一条。之前可能停在上一个查询的某一行，回车会打开错的条目。
- 翻译里改动原文会作废在途请求，旧译文不再闪现。
- 截图选区时鼠标指针按位置切换：选区内是移动、边和角是双向箭头、外面是十字准星，Helmp 不在前台时也一样。

## [0.4.33] - 2026-12-11

### Fixed

- Editing a sticky note: the arrow keys move the cursor again, including with Shift (extend the selection), Option (by word) and Command (line start / end), and Home, End, Page Up/Down and Forward Delete work. ⌘C, ⌘X, ⌘V, ⌘A, ⌘Z and ⇧⌘Z now work on the selected text.

### 简体中文

#### 修复

- 编辑便签时方向键又能移动光标了，Shift（扩展选区）、Option（按词）、Command（行首 / 行尾）组合也都能用，Home、End、Page Up/Down 和向前删除同样生效；选中文字后 ⌘C、⌘X、⌘V、⌘A、⌘Z、⇧⌘Z 能用了。

## [0.4.32] - 2026-12-10

### Fixed

- "Quit Helmp" in the launcher now quits the same way as the menu bar does: sticky notes you just edited are saved, a running recording is finished and helper processes are stopped. Before, an edit made in the last half second could be lost.
- "Clear All History" for the clipboard now rewrites the database file, so text you copied no longer stays in the file's unused space.
- When a coding agent installs a plugin over one you already have and the new copy can't be put in place, the installed version stays.
- A plugin update check that crashes no longer leaves "checking" stuck until you restart Helmp.

### Security

- `helmp://` links can no longer end a pre-filled query with ` !` to skip a command's confirmation page, and links with extra path segments are rejected.
- Updates are only fetched over HTTPS. Plain HTTP is accepted for addresses on this Mac only.
- Usage stats and error reports no longer contain plugin command IDs or a model endpoint's address, and test or dry-run launches never report.

### 简体中文

#### 修复

- 启动器里的「退出 Helmp」和菜单栏的退出走同一条路：刚改过的便签会保存，正在录的屏会收尾，子进程会停掉。之前最后半秒内的改动可能丢失。
- 剪贴板的「清空全部历史」会把数据库文件重写一遍，复制过的文字不再留在文件的空闲空间里。
- coding agent 覆盖安装一个已有的插件时，新的一份换不上去，原来装着的那份会留在原位。
- 插件更新检查中途崩溃后，不会再一直停在「正在检查」直到重启。

#### 安全

- `helmp://` 链接不能再在预填的查询末尾带「 !」来跳过命令的确认页；带多余路径段的链接会被拒绝。
- 更新只走 HTTPS，明文 HTTP 只允许本机地址。
- 使用统计和错误报告不再带插件命令 id 和模型接口地址；自检、演练模式下一律不上报。

## [0.4.31] - 2026-12-09

### Fixed

- When the screen is locked or a system authorization dialog is in front, the launcher no longer reports a false keyboard-focus error; macOS owns the keyboard in that case.
- Crash reports from release builds are symbolicated reliably: the release script now checks that the uploaded debug symbols match the shipped binary.

### 简体中文

#### 修复

- 锁屏或系统授权框在前台时，启动器不再误报「拿不到键盘」的错误（这时键盘本来就归系统）。
- 正式包的崩溃报告堆栈稳定可读：发版脚本会核对上传的调试符号与发布的二进制是同一次构建。

## [0.4.30] - 2026-12-08

### Fixed

- Translate Selection now always uses the text you just selected. Before, selecting new text and pressing the shortcut could sometimes translate the previous selection, or nothing.
- The Chinese ⇄ English auto direction now follows what the text is mostly written in. Chinese with English terms, code, URLs or numbers is translated into English; Chinese that contains “・” or “の” is no longer mistaken for Japanese; English with a few Chinese words is still translated into Chinese.
- The launcher panel no longer shows square shadow corners at the bottom, and its spacing is tighter (search bar 52 pt, rows 40 pt).
- The panel no longer jumps while you type: the content stays pinned to the top, and file results no longer disappear and reappear with each keystroke.

### 简体中文

#### 修复

- 划词翻译总是翻译刚选中的文字。之前选中新的一段再按快捷键，有时翻译的还是上一次的内容，或者是空的。
- 中英互译的方向按原文主要用的语言来定：夹着英文术语、代码、链接或数字的中文译成英文；带「・」「の」的中文不再被当成日文；夹几个汉字的英文仍译成中文。
- 启动器面板底部不再露出直角阴影，上下留白更紧凑（搜索栏 52 pt，行高 40 pt）。
- 打字时面板不再跳动：内容贴顶不被拉伸，文件结果也不会每打一个字先消失再出现。

## [0.4.29] - 2026-12-06

### Fixed

- The launcher panel no longer jumps while you type or clear the search field. The search icon now sits 12 pt from the text instead of 22 pt.

### 简体中文

#### 修复

- 在搜索框打字或删空时，启动器面板不再跳动。搜索图标与文字的间距从 22 pt 改为 12 pt。

## [0.4.28] - 2026-12-05

### Changed

- Two expected states no longer create crash-reporting issues: the launcher panel falling back to the keyboard-only panel and recovering by itself, and opening capture without Screen Recording permission (Helmp shows the permission prompt instead). Both are now recorded as breadcrumbs and anonymous usage events; a panel that still has no keyboard after the fallback is still reported as an error.

### 简体中文

#### 变更

- 两种预期状态不再新建崩溃报告 issue：面板退回非激活面板后自行拿回键盘，以及没有录屏权限时打开截图（Helmp 改为提示去授权）。这两处改记 breadcrumb 和匿名使用事件；退回后仍拿不到键盘时依旧按 error 上报。

## [0.4.27] - 2026-12-04

### Changed

- Helmp now opens as a compact 600 × 60 pt search bar. Search results grow downward at the same width. Extensions and detailed results expand to 720 × 520 pt around the same horizontal center, and returning to search brings the panel back to 600 pt wide.

### 简体中文

#### 变更

- 唤起 Helmp 时，搜索框宽 600 pt、高 60 pt。输入后，搜索结果在同一宽度下向下展开。进入扩展或查看详细结果时，面板以原来的水平中心展开至 720 × 520 pt。返回根搜索时，宽度收回到 600 pt。

## [0.4.26] - 2026-12-04

### Fixed

- Double-clicking a clipboard history item now triggers ⌘C in Helmp and copies the selected item again in its original formats. When auto-paste is enabled, Helmp then sends ⌘V to the previous app. This provides a fresh clipboard entry for workflows such as iOS Simulator clipboard sync.

### 简体中文

#### 修复

- 双击剪贴板历史条目时，Helmp 会触发 ⌘C，按原格式重新复制选中的条目。开启自动粘贴时，随后向原应用发送 ⌘V，方便在 iOS 模拟器等需要同步系统剪贴板的场景中使用。

## [0.4.25] - 2026-11-30

### Fixed

- Translate now picks up the text you had selected in another app when you open Helmp with the regular shortcut and then type `fy ` or press Tab on Translate. Before, the source stayed empty and you had to paste it yourself; only the dedicated Translate shortcut filled it in. Apps that don't expose the selection (Chrome, Electron apps) are read with a copy that is undone right away, and a selection never carries over to the next time you open Helmp.

### 简体中文

#### 修复

- 在别的 App 里选中文字后，用普通快捷键唤起 Helmp、再输入 `fy ` 或在「翻译」上按 Tab 进入翻译，原文会自动填入选中的文字。以前只有翻译专用快捷键会带入，这条路径原文为空、要自己再粘贴。读不到选中文字的 App（Chrome、Electron 应用）用一次随即还原的复制来取；上一次的选中文字不会带到下一次唤起。

## [0.4.24] - 2026-11-30

### Changed

- The launcher opens as a single search bar with nothing below it, like Spotlight: no more suggestions, recent items or quick commands on an empty query. As you type, the panel grows downward to fit the results (its top edge stays put) up to 520 pt, then the list scrolls with a fade at the bottom; delete the text and it shrinks back to one line. While an input method is composing, the panel waits for the committed text before searching. The main search shows only the list, without the bottom bar or the detail pane: the selected row says what Return does and shows ⌘K. Press Tab to open an extension at the full 720 × 520 size, as before. If nothing matches, one line says so.

### 简体中文

#### 变更

- 启动器呼出时只有一行搜索栏，下面什么都不显示（类似 Spotlight），不再摆首页推荐、最近使用和快捷命令。打字后面板按结果向下长高（顶边不动），最高 520 pt，再多就在列表里滚动、底部渐隐；删空后收回一行。输入法组字期间先不搜，上屏后再搜。根搜索只显示列表，没有底栏和右侧详情栏：选中行右侧写着回车做什么，并带 ⌘K。按 Tab 进入扩展时仍是完整的 720 × 520。没有结果时只多一行提示。

## [0.4.23] - 2026-11-29

### Added

- Screenshot: a Text tool (T) in the annotation toolbar. Click inside the selection to type, Chinese input methods included; Return or a click elsewhere places the text, Esc discards it. Text uses the current color and one of four sizes, can be dragged to a new spot, and ⌘Z undoes it. Copy, Save and Pin include it exactly where it appears on screen.
- Region screen recording. In the screenshot toolbar, switch Capture to Record and click Start Recording, or set a Record Screen Area shortcut in Settings › Screenshot (none by default) to start recording as soon as you release the mouse. While recording, a red frame marks the area and a bar below it shows the time and a Stop button; the menu bar shows the time too. Stop with that button, the menu bar item, <kbd>esc</kbd> or the shortcut again. The MP4 is saved to your screenshot folder, with Copy File and Show in Finder. System audio (on by default) and the microphone (off by default) can be switched on the toolbar or in Settings; without microphone access only the screen and system audio are recorded. The frame and the bar are never in the video. You can stop while recording is still starting, and if macOS doesn't start or finish the recording in time, Helmp says so instead of staying busy. A recording is written to a hidden folder first and only then moved to its final name, so it never replaces or deletes another file with the same name. Needs macOS 15 or later.
- Settings › Models: Test Connection now also fetches the provider's model list (OpenAI-compatible APIs, Ollama and Anthropic). Once it arrives, the Model field shows a ⌄ and a list below it that filters as you type, with ↑↓ to move, ↩ to choose and Esc to close; you can still type a model that isn't listed. The list is fetched even if the connection test fails (say, before a model name is filled in), and if the provider doesn't list its models, the status line says why.

### Fixed

- Screenshot and Recognize Text now highlight the window under the pointer as soon as the capture screen appears, instead of only after you move the mouse. With several displays, only the display under the pointer is highlighted, including when the pointer sits right on the seam between two displays or moves to another display.
- The Recognize Text result window now always takes the keyboard, so Esc, Return, and ⌘T work right away. Before, if macOS didn't bring Helmp to the front (or another app took it back), your keys went to that app and Esc couldn't close the result.
- The Recognize Text result window no longer disappears when you open and close the launcher panel while it's on screen.

### 简体中文

#### 新增

- 截图：标注工具栏新增「文字」工具（T）。在选区里点一下就能打字，中文输入法照常组字；回车或点别处落字，Esc 放弃。文字用当前颜色，字号有四档，落下后可以拖到别处，⌘Z 可撤销。复制、保存、钉图的结果里文字的位置、颜色、字号和屏幕上一致。
- 区域录屏。在截图工具栏上把「截图」切到「录屏」，点「开始录制」；或在「设置 › 截图」里给「区域录屏」录一个快捷键（默认不设），框选后松开鼠标就开始录。录制中选区外有一圈红框，下方浮条显示时长和「停止」，菜单栏上也显示时长。点停止、点菜单栏、按 <kbd>esc</kbd> 或再按一次快捷键都能停。mp4 存到截图保存位置，可以复制文件或在访达中显示。系统声音（默认开）和麦克风（默认关）在工具栏或设置里切换；没有麦克风权限时只录画面和系统声音。红框和浮条不会被录进视频。还在开始录制时也能停；macOS 迟迟没开始或没写完时，Helmp 会说明，不会一直显示忙。录屏先写到一个隐藏文件夹，写完才移到最终文件名，不会覆盖或删掉同名的其他文件。需要 macOS 15 或更新。
- 设置 › 模型：「测试连接」时会顺带拉取服务商的模型列表（OpenAI 兼容接口、Ollama、Anthropic）。拉到后模型名输入框右侧出现 ⌄，框下方弹出随输入实时筛选的列表，↑↓ 选择、↩ 确认、Esc 收起；列表里没有的模型照样可以手填。连接测试失败（比如还没填模型名）时列表也照常拉取；服务商不提供列表时，状态行会说明原因。

#### 修复

- 截图和截图识别文字的选区界面一出现，就高亮鼠标指针下的窗口，不用先动一下鼠标。多块显示器时只高亮指针所在的那块，指针正好在两块屏的交界处、或移到另一块屏上时也一样。
- 识别文字的结果窗口一定拿得到键盘，Esc、回车、⌘T 直接生效。以前 macOS 没让 Helmp 到前台（或前台又被别的 App 拿走）时，按键会进到那个 App，Esc 关不掉结果窗口。
- 识别结果窗口开着时，打开再收起启动面板，结果窗口不再跟着消失。

## [0.4.22] - 2026-11-27

### Fixed

- Sticky notes: when notes can’t be written to disk, cards show a “Not saved” tag and the Notes scope lists a warning with a retry action; Helmp retries every 5 seconds and once more on quit. Creating, deleting, closing, moving and resizing notes are retried too, not only text edits. If the notes file couldn’t be read at launch, Helmp re-reads it and merges the notes on disk back instead of refusing to save for the rest of the session.
- Plugins: a bundled MCP server is now confirmed by its whole command line, which the permission list shows in full. A new version that changes the arguments, environment or working directory is paused until you confirm it, instead of only when the program name changed. Plugins with an MCP server that you already turned on ask for confirmation once after this update.
- Plugins: when an update, or `helmp_plugin_install`, replaces the files of a plugin that runs code (scripts, schedules, MCP servers), the plugin is paused until you confirm it again, even if its permissions are the same. Editing your own plugin’s files in place still reloads without asking.
- Sticky notes: each unreadable notes file is backed up under its own timestamped name (the three most recent are kept), so a second corruption no longer overwrites the first backup. Typing in a note no longer rebuilds the menu bar.
- Privacy: when the settings file can’t be read, anonymous usage statistics and crash reports now stay off instead of being switched back on, and saving settings afterwards no longer writes them back as on. You can turn them on again in Settings › General.
- Privacy: crash reports now also replace your home folder with `~` in stack frame file names and in the list of loaded binaries, so an app installed under `~/Applications` no longer sends a path containing your user name.

### 简体中文

#### 修复

- 便签：写不进磁盘时，卡片上显示「未保存」，便签范围顶部出现提示并可回车立即重试；Helmp 每 5 秒自动重试，退出时再试一次。新建、删除、关闭、拖动、缩放和正文一样会重试。启动时读不出便签文件的，会重新读取并把磁盘上的便签并回来，不再整场会话拒绝保存。
- 插件：自带 MCP 服务器的插件现在按完整命令行确认，权限列表里显示整条命令。新版本改了参数、环境变量或工作目录就暂停等你确认，不再只看程序名。已经启用的这类插件在本次更新后需要重新确认一次。
- 插件：会运行代码的插件（脚本、定时任务、MCP 服务器）经更新或 `helmp_plugin_install` 换了文件时，即使权限没变也暂停等你重新确认。直接在插件目录里改自己的插件仍然不用确认、照常重载。
- 便签：每次读不出的便签文件各自按时间戳备份（保留最近三份），第二次损坏不再覆盖第一次的备份；在便签里打字不再触发菜单栏重建。
- 隐私：设置文件读不出时，匿名使用统计与崩溃报告保持关闭，不再被重新打开；之后保存设置也不会把它写回「开」。需要时可在「设置 › 通用」里重新打开。
- 隐私：崩溃报告里堆栈帧的文件名和已加载程序列表中的家目录也换成 `~`，App 装在 `~/Applications` 下时不再带出含用户名的路径。

## [0.4.21] - 2026-11-26

### Fixed

- Clipboard history shows a preview of the first available image in files copied from Finder and still lists the file paths.

### 简体中文

#### 修复

- 从访达复制文件后，剪贴板历史详情会预览第一张仍可访问的图片，同时保留文件路径。

## [0.4.20] - 2026-11-26

### Fixed

- When macOS opens the launcher panel slowly and Helmp has already fallen back to the keyboard-only panel, Helmp now switches the panel back once it becomes active, so input methods such as Chinese Pinyin compose again without reopening the panel. A fallback that restored the keyboard is now reported to crash reporting as a warning instead of an error; a panel that still has no keyboard is still an error.

### 简体中文

#### 修复

- 面板唤起较慢、Helmp 已退回只收键盘的面板时，Helmp 获得前台后会把面板改回原样，中文等输入法不用重新唤起就能组字。退回后键盘已恢复的情况改为以警告级别报给错误监控，退回后仍拿不到键盘的情况仍按错误上报。

## [0.4.19] - 2026-11-21

### Fixed

- The launcher panel could appear without taking the keyboard: typing went nowhere and clicking the search box did nothing (reported when opening clipboard history from a browser). If the panel hasn't received the keyboard shortly after it opens, Helmp now takes it back, and reports the case to crash reporting (no search text or clipboard content is sent).
- The source language, target language, and model controls in Translate now open a dropdown that matches the width and color of its control, with no shadow. Translation reruns when you choose a different option.

### 简体中文

#### 修复

- 唤起面板后偶尔拿不到键盘：打字没反应、点搜索框也没反应（从浏览器叫出剪贴板历史时遇到）。现在面板打开后若没拿到键盘，Helmp 会把键盘要回来，并把这种情况报给错误监控（不发送搜索内容和剪贴板内容）。
- 翻译面板的源语言、目标语言和模型控件现在会弹出下拉菜单。菜单与控件等宽、同色，且没有阴影。选中不同选项后会重新翻译。

## [0.4.18] - 2026-11-20

### Added

- Plugins can provide color themes. Declare `themes` in `plugin.json` with a light and a dark set of four colors (background, text, accent, selection), an optional image shown behind the search bar, and optional dates. Pick a theme in Settings › Appearance, under Light / Dark / Auto: a theme only changes colors, for the launcher panel, Settings and the welcome window. A theme with dates (`MM-DD` ranges every year, wrapping over New Year if needed, or `YYYY-MM-DD` ranges) switches on by itself during them and hands back to your choice afterwards; Settings says which theme is on and until when, offers "Not today", and "Switch themes by date" turns this off. Turning the plugin off or uninstalling it returns to the default colors right away. Validation rejects colors and images that would make text hard to read and says by how much. Themes are a permission you confirm when turning the plugin on. See the plugin docs and `examples/plugins/com.example.seasonal-themes`.

### 简体中文

#### 新增

- 插件可以提供界面主题。在 `plugin.json` 里声明 `themes`：浅色、深色各一套四个颜色（底色、文字、强调色、选中色），可选一张铺在搜索栏后面的图片，可选生效日期。在「设置 › 外观」里「跟随系统 / 浅色 / 深色」下面选主题：主题只换配色，启动器面板、设置窗口、引导窗口都会换上。带日期的主题（`MM-DD` 每年重复，可以跨年；或 `YYYY-MM-DD` 只那一段）到日子自动换上，过后恢复你选的主题；设置里会说明哪个主题生效、到哪天，可以「今天不用」，「按日期自动切换主题」开关可以整个关掉。停用或卸载插件后马上回到默认配色。校验会拦下让文字看不清的配色和图片，并说明差多少。主题是一项权限，启用插件时确认。详见插件文档和 `examples/plugins/com.example.seasonal-themes`。

## [0.4.17] - 2026-11-20

### Added

- Plugins can provide search-box greetings: a line of text shown in the empty global search box, such as a quote of the day or a note for a special date. Declare `greetings` in `plugin.json` with a rotation (every open, or once a day) and optional entries for specific dates (`MM-DD` every year, or `YYYY-MM-DD`). Greetings are a permission you confirm when turning the plugin on, and each plugin's greetings can be turned off in Settings › Plugins. See the plugin docs and `examples/plugins/com.example.daily-quote`.
- Plugins can run scripts on a schedule and post notifications. Declare `schedules` in `plugin.json` to run a script from the plugin folder every N minutes (5 minutes at the shortest), every day at a set time, or on a date (`MM-DD` every year, or `YYYY-MM-DD`). Tasks run only while Helmp is running; a daily or dated task missed earlier the same day (say, while the Mac was asleep) runs once when Helmp starts or the Mac wakes. A script can print `{"notify": {"title", "body", "url"}}` to post a macOS notification (the plugin declares `"permissions": ["notifications"]`); Helmp asks macOS for permission once and doesn't ask again if it's denied. Running scripts in the background and sending notifications are permissions you confirm when turning the plugin on. Settings › Plugins shows each task's last run and result and can turn a single task off; turning a plugin off, uninstalling it or quitting Helmp stops its running scripts. From a terminal: `helmp plugins schedules [list | run <plugin>/<task> | watch]`. See the plugin docs and `examples/plugins/com.example.weather-reminder`.

### 简体中文

#### 新增

- 插件可以提供搜索框寄语：全局搜索、输入框为空时在搜索框里显示一句话，比如每日一句、特定日期的一句话。在 `plugin.json` 里声明 `greetings`，可选轮换方式（每次打开 / 每天一条），也可以按日期指定（`MM-DD` 每年重复，或 `YYYY-MM-DD`）。寄语是一项权限，启用插件时确认；「设置 › 插件」里可以按插件关掉。详见插件文档和 `examples/plugins/com.example.daily-quote`。
- 插件可以定时运行脚本、发系统通知。在 `plugin.json` 里声明 `schedules`，让插件目录里的脚本每隔 N 分钟（最短 5 分钟）、每天固定时刻、或在某个日期（`MM-DD` 每年重复，或 `YYYY-MM-DD`）运行。只在 Helmp 运行时触发；每天 / 指定日期的任务当天错过了（比如电脑在睡眠），会在 Helmp 启动或电脑唤醒后补跑一次。脚本打印 `{"notify": {"title", "body", "url"}}` 即可发一条 macOS 通知（插件要声明 `"permissions": ["notifications"]`）；Helmp 只向系统请求一次授权，被拒绝后不再请求。「在后台定时运行脚本」「发送通知」是两项权限，启用插件时确认。「设置 › 插件」里能看到每个任务的上次运行时间和结果，也能单独停用某个任务；停用、卸载插件或退出 Helmp 时，正在跑的脚本会被结束。命令行：`helmp plugins schedules [list | run <插件>/<任务> | watch]`。详见插件文档和 `examples/plugins/com.example.weather-reminder`。

## [0.4.16] - 2026-11-19

### Added

- Plugins installed from the Plugin Center or a plugin source now update automatically, once a day on the same schedule as Helmp's own update check. Updates whose permissions are unchanged install quietly and stay on; ones that ask for more are installed but paused for your review. Failures leave the old version in place and retry later, and a plugin that's running is updated on the next try. Settings › Plugins has an "Automatically update plugins" switch with the last check's time and result, and a "Check Now" button; from a terminal, `helmp plugins update [--all | <id>]`.
- Plugins get their own data folder, `HELMP_PLUGIN_DATA_DIR` (`plugin-data/<id>/` in Helmp's data folder), for scripts, list scripts and bundled MCP servers. Updates and reinstalls never touch it.
- Plugins installed from the Plugin Center or a source can be uninstalled in Settings, which asks whether to delete the plugin's data too (`helmp plugins uninstall <id> [--delete-data]`).
- Custom plugin sources may include JPEG, WebP and GIF images and larger plugins (4 MiB per file, 16 MiB per plugin). The Plugin Center's limits are unchanged.

### Security

- Every downloaded plugin file is checked by content: images must match their extension's file header, and all other files must be UTF-8 text.

### 简体中文

#### 新增

- 从插件中心或插件源安装的插件现在会自动更新：每天一次，和 Helmp 自己的更新检查同一个节奏。权限没变的静默装上、保持启用；权限变了的装上后暂停，等你确认。失败时旧版本保持不变、稍后再试；正在运行的插件下次再更新。「设置 › 插件」新增「自动更新插件」开关，显示上次检查的时间和结果，并有「现在检查」按钮；命令行：`helmp plugins update [--all | <id>]`。
- 插件有了自己的数据目录 `HELMP_PLUGIN_DATA_DIR`（Helmp 数据目录下的 `plugin-data/<id>/`），脚本、列表脚本和插件带的 MCP 服务器都能用，更新和重装都不会动它。
- 从插件中心或插件源安装的插件可以在设置里卸载，卸载时会问要不要一并删除插件数据（`helmp plugins uninstall <id> [--delete-data]`）。
- 自定义插件源里的插件可以带 JPEG、WebP、GIF 图片，体积上限也放宽了（单个文件 4 MiB、每个插件 16 MiB）。插件中心的限制不变。

#### 安全

- 下载的每个插件文件都按内容核对：图片的文件头必须和扩展名一致，其余文件必须是 UTF-8 文本。

## [0.4.15] - 2026-11-19

### Fixed

- The app icon is now centered on the visual weight of the white mark, so the "H" no longer looks off-center to the left in the Dock.
- The screenshot toolbar now stays clear of the notch and menu bar (the macOS display safe area) when a selection reaches the top of the screen.

### 简体中文

#### 修复

- App 图标改为按白色标志的重心居中，Dock 里的「H」不再看起来偏左。
- 截图工具栏在选区贴近屏幕顶部时会避开刘海和菜单栏（macOS 显示器安全区）。

## [0.4.14] - 2026-11-19

### Fixed

- The Clipboard History entry on the home screen now shows its subtitle in Chinese when the interface language is Chinese.
- Messages shown when a built-in feature (MCP Tools, Agent Sessions, Manifest Plugins) is turned off now consistently point to Settings › Plugins › Built-in Features, instead of calling it an extension or plugin.

### 简体中文

#### 修复

- 首页「剪贴板历史」入口的副标题在中文界面下不再显示英文。
- 内置功能（MCP 工具、Agent 会话、清单插件）关闭时的提示统一指向「设置 › 插件 › 内置功能」，不再把它们叫作「扩展」或「插件」。

## [0.4.13] - 2026-11-18

### Added

- Sticky notes now render Markdown as you write: headings, bullet lists, checkboxes, bold, italic, inline code and links. The markers (`#`, `**`, `- [ ]`) only show faintly on the line with the cursor, so formatting stays editable. Click a checkbox to tick it without entering edit mode; links open in your browser (http/https only). Notes are still stored as plain Markdown, and Chinese input methods work as in any native text field.
- Custom plugin sources: besides the public Plugin Center, browse and install plugins from registries you host yourself (same layout, optional auth header). Manage them in Settings › Plugins › Plugin Sources, with `helmp plugins source add|list|remove`, or open `helmp://add-plugin-source?url=…` to pre-fill the form. Tokens live in the Keychain and are only sent to the source's own host; plugins update only from the source they were installed from, and the same checks apply as in the Plugin Center. See [docs/plugin-center.md](docs/plugin-center.md#custom-plugin-sources).
- Drag the grip in the corner of a note to resize it (bottom-right, or bottom-left for notes docked on the right edge). Sizes range from 220×140 up to 640×720, capped at half the screen width and three quarters of its height, and each note remembers its own size.

### Changed

- When a docked note expands, the other tabs on that edge slide out of its way like the Dock instead of being covered.

### 简体中文

#### 新增

- 便签支持所见即所得的 Markdown：标题、列表、复选框、粗体、斜体、行内代码和链接。`#`、`**`、`- [ ]` 这些标记只在光标所在行淡淡显示，格式随时可改；复选框不进编辑也能直接点；链接点了用浏览器打开（只开 http/https）。正文仍按 Markdown 原文保存，中文输入法和普通原生输入框一样好用。
- 自定义插件源：除了公开的插件中心，还能从自己托管的注册表（结构相同，可带鉴权请求头）浏览和安装插件。在「设置 › 插件 › 插件源」里、用 `helmp plugins source add|list|remove` 管理，或打开 `helmp://add-plugin-source?url=…` 预填表单。令牌只存钥匙串、只发给源自己的主机；插件只从安装它的源更新，校验规则和插件中心一样。详见 [docs/plugin-center.zh-CN.md](docs/plugin-center.zh-CN.md#自定义插件源)。
- 拖便签角上的把手可以改大小（右下角；贴在右边的便签在左下角）。最小 220×140，最大 640×720，且不超过屏幕宽度一半、高度四分之三；每张便签各自记住大小。

#### 变更

- 吸边便签展开时，同一侧的其他耳标会像 Dock 一样滑开让位，不再被盖住。

## [0.4.12] - 2026-11-17

### Fixed

- Sticky notes now leave edit mode and tuck back to the screen edge when you switch to another app after typing; hovering the tab still expands the note afterwards.
- Expanding and collapsing a docked note on hover is now a smooth 160 ms animation instead of an instant jump.

### 简体中文

#### 修复

- 便签输入后切到别的 App，会退出编辑并收回边缘，之后悬停耳标仍能展开。
- 吸边便签悬停展开 / 收起改为 160ms 平滑过渡，不再一下跳过去。

## [0.4.11] - 2026-11-17

### Added

- Sticky notes. Type `s` followed by your text in the launcher (or `note ` / `便签 `) and press Return to pin a note to the right edge of the screen. Docked notes line up as bookmark tabs along the edge and expand when you hover over them; click to edit in place, or drag a note anywhere to float it and drag it back near an edge to dock it again. The Notes scope lists every note, including closed ones, with text and pinyin search; ⌘K offers Pin to Desktop and Delete. The menu bar adds Dock All Notes and Hide/Show All Notes, and New Note can be bound to a global shortcut in Settings › Extensions (unbound by default). Notes are saved on your Mac and survive restarts, including text typed right before quitting. Usage statistics only record that a note was created, docked or deleted, never its text.

### 简体中文

#### 新增

- 便签。在启动器里输入 `s` 加内容（也可以用 `note ` / `便签 ` 开头），回车就把便签贴到屏幕右边缘。吸边的便签像书签耳标一样沿边排队，鼠标移上去展开，点一下原地编辑；拖到别处就变成浮动便签，再拖回边缘附近会重新吸边。「便签」Scope 列出全部便签（含已关闭的），支持正文和拼音搜索，⌘K 里有「钉回桌面」「删除」。菜单栏新增「全部收边」和「隐藏 / 显示全部便签」，「新建便签」可在「设置 › 扩展」里绑定全局快捷键（默认不绑定）。便签保存在本机，重启后还在，退出前刚输入的内容也不会丢。使用统计只记录新建、吸边、删除这几个动作，不发送便签内容。

## [0.4.10] - 2026-11-17

### Changed

- Clipboard history keeps formatting. Text copied from web pages, documents and code editors is saved with its rich-text forms (RTF, HTML and RTFD), and pasting it from the history brings back the bold, links, lists and code colors. Plain-text editors still get plain text, and Paste as Plain Text (⌥↵) still drops the formatting. Each item keeps at most 1 MB of rich text; a form that doesn't fit, such as a note with large images, is skipped and the text is saved as before. History from earlier versions is kept and pastes as plain text.

### 简体中文

#### 变更

- 剪贴板历史保留格式。从网页、文档、代码编辑器复制的文字会连同富文本表示（RTF、HTML、RTFD）一起保存，从历史里粘贴时粗体、链接、列表和代码高亮都会回来。纯文本编辑器照样拿到纯文本，「粘贴为纯文本」（⌥↵）照样去掉格式。每条最多保留 1 MB 富文本；放不下的那种表示（比如带大图的笔记）不保存，文字照常记录。旧版本的历史全部保留，按纯文本粘贴。

## [0.4.9] - 2026-11-15

### Added

- Anonymous usage statistics and crash reports, so problems can be found and fixed faster. Only event names, the enabled built-in providers and the version are sent, together with a random install ID; never what you type or copy. Turn it off any time in Settings › General › Privacy.

### 简体中文

#### 新增

- 匿名使用统计与崩溃报告，方便更快发现和修复问题。只发送事件名、启用的内置功能和版本号，外加一个随机安装 ID；不发送你输入或复制的内容。可随时在「设置 › 通用 › 隐私」里关闭。

## [0.4.8] - 2026-11-15

### Fixed

- Scrolling through the Agent list with the knob or arrow keys no longer marks each conversation as read the moment you move past it. The list used to re-sort under you, so the selection jumped away and you could not keep scrolling down. Conversations you looked at are now marked read together when the panel closes; Mark All as Read still takes effect right away.

### 简体中文

#### 修复

- 用旋钮或方向键在 Agent 列表里往下翻时，不再一离开某条会话就把它标成已读。以前列表会马上按已读重新排序，选中项跳走、没法继续往下翻。现在看过的会话在收起面板时一起标为已读；「全部标为已读」仍然立即生效。

## [0.4.7] - 2026-11-15

### Changed

- The screenshot toolbar is easier to scan. Close sits on the far left, set apart by a divider, and Copy stays on the far right with Pin just before it. The order is now Close | selection and annotation tools | Undo, Redo | Save, Recognize Text, Pin, Copy. A pinned screenshot's toolbar follows the same rule: Close | Save, Recognize Text, Copy. Shortcuts are unchanged. (First listed under 0.4.6, which was not published on its own.)

### Fixed

- Zooming a pinned screenshot with the scroll wheel no longer lags behind. Fast scrolling used to queue up window resizes, so the screenshot kept changing size after you stopped. Mouse wheel steps now ease smoothly instead of jumping, and trackpad zoom follows your fingers.

### 简体中文

#### 变更

- 截图工具栏重新排了顺序，不容易点错。关闭放到最左边，用分隔线隔开；复制仍在最右边，钉住紧挨在它左边。现在的顺序是：关闭 | 调整选区和标注工具 | 撤销、重做 | 保存、识别文字、钉住、复制。钉图窗口的按钮按同样的规则排：关闭 | 保存、识别文字、复制。快捷键不变。（原记在 0.4.6 下，0.4.6 没有单独发布。）

#### 修复

- 在钉图上用滚轮缩放不再卡顿、延迟。以前滚得快时改窗口大小的操作会排队，停手后图还在继续变大变小。现在鼠标滚轮每一格平滑过渡、不再一跳一跳，触控板缩放跟手。

## [0.4.6] - 2026-11-14

### Changed

- The screenshot toolbar is easier to scan. Close sits on the far left, set apart by a divider, and Copy stays on the far right with Pin just before it. The order is now Close | selection and annotation tools | Undo, Redo | Save, Recognize Text, Pin, Copy. A pinned screenshot's toolbar follows the same rule: Close | Save, Recognize Text, Copy. Shortcuts are unchanged.

### 简体中文

#### 变更

- 截图工具栏重新排了顺序，不容易点错。关闭放到最左边，用分隔线隔开；复制仍在最右边，钉住紧挨在它左边。现在的顺序是：关闭 | 调整选区和标注工具 | 撤销、重做 | 保存、识别文字、钉住、复制。钉图窗口的按钮按同样的规则排：关闭 | 保存、识别文字、复制。快捷键不变。

## [0.4.5] - 2026-11-13

### Added

- Screenshot History keeps the final image of your last 10 screenshots that you copied, saved, pinned or recognized (annotations included). Search "Screenshot History" to pin one again, copy it, save it, recognize its text, show it in Finder or delete it. Images are stored locally in `capture-history/` in the data folder; turn the history off in Settings › Screenshot, which also deletes it.
- Scroll over a pinned screenshot to zoom it around the pointer, from 10% to 800%. Trackpad scrolling and pinching zoom smoothly, and the zoom level appears briefly.

### Changed

- <kbd>⌘W</kbd> closes the screenshot selection screen, a pinned screenshot or the text recognition window, just like <kbd>esc</kbd>.

### Fixed

- The text recognition window takes the keyboard as soon as it appears, even when another app was in front, so <kbd>↵</kbd>, <kbd>⌘T</kbd> and <kbd>esc</kbd> work without clicking it first. Closing it returns focus to the app you were using, including when you recognize text from a pinned screenshot.
- The launcher panel no longer has a title bar, so macOS can't show close, minimize, and zoom buttons in its top-left corner. Chinese input methods, the glass background, and rounded corners work as before.
- Pasting from clipboard history no longer fails silently. Without Accessibility permission, Helmp still copies the item, explains why it couldn't paste, and offers a button that opens the Accessibility pane in System Settings. Helmp also waits for the app you were using to return to the front before it presses <kbd>⌘V</kbd>. If that app doesn't come back within 1.5 seconds, Helmp reports the problem instead of sending the keystroke to the wrong app or to itself.

### 简体中文

#### 新增

- 截图历史：保留最近 10 张复制、保存、钉图或识别过文字的截图的最终图（含标注）。搜「截图历史」可以再钉到屏幕上、复制、另存为、识别文字、在访达中显示或删除。图片只存在本机数据目录的 `capture-history/` 里；可在「设置 › 截图」里关掉，关掉时一并删除。
- 在钉图上滚动滚轮以光标为中心缩放，范围 10%–800%。触控板滚动和捏合连续缩放，并短暂显示缩放比例。

#### 变更

- <kbd>⌘W</kbd> 和 <kbd>esc</kbd> 一样可以关闭截图界面、钉图和识别结果窗口。

#### 修复

- 识别结果窗口出现后立即接收键盘，别的 App 在前台时也一样，<kbd>↵</kbd>、<kbd>⌘T</kbd>、<kbd>esc</kbd> 不用先点一下就能用。关闭后焦点回到原来的 App，从钉图上识别文字时也是。
- 启动器面板去掉了标题栏，左上角不会再出现关闭、最小化、缩放按钮。中文输入法、毛玻璃背景和圆角都不受影响。
- 从剪贴板历史粘贴不再悄悄失败。没有辅助功能权限时仍会复制，并说明没能粘贴的原因，提供直达「系统设置 › 辅助功能」的按钮。按 <kbd>⌘V</kbd> 前会等原来的 App 回到前台；1.5 秒内没回来就报错，不会把按键发给别的 App 或 Helmp 自己。

## [0.4.4] - 2026-11-11

### Added

- Screenshot selections support rectangle, ellipse, line, arrow, pen, highlighter, and rectangular mosaic annotations. Choose a preset or enter a hex color, adjust stroke and mosaic block sizes, and use <kbd>⌘Z</kbd> / <kbd>⇧⌘Z</kbd> to undo or redo. Copy is the rightmost action.
- Completed agent replies preserve Markdown formatting and remember which completion you have read.

### Changed

- Clipboard history targets 50 MB of saved content. When it exceeds that size, Helmp removes the oldest unpinned items older than 72 hours first. Copies over 50 MB keep a local record of their time, type, and size.

### Fixed

- Global shortcuts respond to system events immediately. Screenshot overlays open without a popup animation or an extra wait when the launcher is hidden. On macOS 26 and later, ScreenCaptureKit provides full-resolution frames directly in memory. The system screenshot utility remains available as a fallback.

### 简体中文

#### 新增

- 截图选区支持矩形、椭圆、直线、箭头、画笔、荧光笔和框选马赛克。可用预设色或输入十六进制颜色，调整笔宽和马赛克块大小，并用 <kbd>⌘Z</kbd> / <kbd>⇧⌘Z</kbd> 撤销或重做。复制按钮位于最右侧。
- 已完成的 Agent 回复保留 Markdown 格式，并记住已经查看过的完成结果。

#### 变更

- 剪贴板历史以 50 MB 为清理目标。超过时优先清理 72 小时前最旧的未置顶条目。单次复制超过 50 MB 时，本地只记录时间、类型和大小。

#### 修复

- 全局快捷键收到系统事件后立即响应。启动器已收起时，截图直接取屏，遮罩关闭弹出动画。macOS 26 及以上通过 ScreenCaptureKit 直接获取内存里的全分辨率画面，必要时回退到系统截图工具。

## [0.4.3] - 2026-11-11

### Changed

- "Helmp Settings" no longer appears in search results, where it was easy to mistake for macOS System Settings. The bottom-right of the panel now shows <kbd>⌘,</kbd> to open Helmp's settings, and the shortcut works from the panel. The menu bar still has "Settings…".

### 简体中文

#### 变更

- 「Helmp 设置」不再出现在搜索结果里，免得和 macOS 的「系统设置」混在一起。面板右下角常驻提示 <kbd>⌘,</kbd>，在面板里按它打开 Helmp 设置；菜单栏的「设置…」仍然可用。

## [0.4.2] - 2026-11-11

### Added

- Settings › About has a "Contact the Author" section with the author's name and a link to the blog.

### Changed

- "Screenshot" (<kbd>⇧⌘1</kbd>) and "Recognize Text in Screenshot" (<kbd>⇧⌘2</kbd>) are shown as two separate shortcuts everywhere. Settings › Extensions used to show a single shortcut on the "Screenshot & OCR" row (the OCR one), and Settings › Screenshot only the Screenshot one, so it looked like one shortcut. Both now appear side by side, each with its own recorder, and recording one with the other's combination is refused by name. Search results and the home view show each command's own shortcut. Existing settings are kept.
- Clipboard history opens with the most recent item selected instead of a pinned item at the top (pinned items stay listed where they are).
- Double-clicking a clipboard item pastes it into the app you came from, like <kbd>↵</kbd> (it used to only copy). With auto-paste off or without the Accessibility permission it copies, as <kbd>↵</kbd> does.
- <kbd>Esc</kbd> in clipboard history closes the panel directly instead of going back to the main search; the next time the panel opens it starts from the main search.

### Fixed

- Much lower CPU use while idle. Codex threads whose details can't be read are retried every 10 seconds instead of every second, agent folders are scanned every 5 seconds while the panel is closed (every second while it's open), and the menu bar only wakes up when there is something to do.
- Release notes in Settings › About are shown as headings and bullet points instead of raw Markdown (`### Added`, `<kbd>⇧⌘1</kbd>`).

### 简体中文

#### 新增

- 设置 › 关于新增「联系作者」：作者名字和博客链接。

#### 变更

- 「截图」（<kbd>⇧⌘1</kbd>）和「截图识别文字」（<kbd>⇧⌘2</kbd>）在各处都显示成两条独立的快捷键。以前「设置 › 扩展」里「截图与文字识别」一行只有一个快捷键（其实是识别文字的那条），「设置 › 截图」里只有截图的那条，看起来像只有一个。现在两条并排列出、各自录制，把一条录成另一条正在用的组合会被指名拦下。搜索结果和首页上各自显示自己的快捷键。已有设置保持不变。
- 打开剪贴板历史时默认选中最近的一条，而不是排在最前的置顶记录（置顶的仍列在原处）。
- 双击剪贴板条目和回车一样，粘贴到你刚才所在的 App（以前只复制）。关了自动粘贴或没有辅助功能权限时和回车一样只复制。
- 在剪贴板历史里按 <kbd>Esc</kbd> 直接收起面板，不再退回主搜索；下次唤起从主搜索开始。

#### 修复

- 空闲时 CPU 占用大幅降低。读不到详情的 Codex 线程改为每 10 秒重试（原来每秒），面板收起时每 5 秒扫描一次 agent 目录（打开时仍是每秒），菜单栏只在有事时才唤醒。
- 设置 › 关于里的更新说明按小标题和列表显示，不再露出 Markdown 原文（`### Added`、`<kbd>⇧⌘1</kbd>`）。

## [0.4.1] - 2026-11-11

### Added

- Snipaste-style screenshots. "Screenshot" (<kbd>⇧⌘1</kbd>, also in the menu bar) freezes every display first, then you select on the still image: drag in any direction, or click to pick the window under the mouse. The selection stays put; drag its handles to resize it or drag inside to move it. A toolbar at its bottom-right offers Save, Copy, Pin, Recognize Text and Close. <kbd>↵</kbd> or a double-click inside copies, <kbd>⌘C</kbd> copies, <kbd>⌘S</kbd> saves (a save dialog opening in the screenshot folder from Settings), <kbd>Esc</kbd> quits, and a right-click clears the selection (a second one quits). Copy and Save confirm with a short "Copied" / "Saved" notice. Images keep the display's full pixel resolution and color profile. "Pin" turns the selection into an always-on-top floating image at the same spot: drag it anywhere, hover it for Copy / Save / Recognize Text / Close, press <kbd>Esc</kbd> or double-click to close it; pin as many as you like. Change the shortcut in Settings › Screenshot. The old "Screenshot to Clipboard" and "Screenshot and Save" commands open the same screen (Return saves in the latter), so recent items and shortcuts that point at them keep working.
- "Recognize Text in Screenshot" (<kbd>⇧⌘2</kbd>) uses the same frozen screen and recognizes the moment you release the mouse. The text appears in a floating window next to the selection ("Recognizing…" first), titled like "2 lines · English", with Copy (<kbd>↵</kbd>), Translate (<kbd>⌘T</kbd>), Open Link for QR codes (<kbd>⌘O</kbd>) and Close (<kbd>Esc</kbd>). Non-empty text is still copied automatically, and the window says so; when nothing is found it says that too.

### Fixed

- Results shown after an action that ran with the panel hidden (a missing-permission notice, an error) no longer vanish right away. When another process hands focus back a moment after the panel reappears, the panel now takes focus back instead of hiding. This is why "Screenshot" and "Recognize Text in Screenshot" seemed to do nothing.
- Searching "截图", "jt" or "screenshot" lists "Screenshot" first again, even if you use "Recognize Text in Screenshot" more often.

### 简体中文

#### 新增

- Snipaste 式截图。「截图」（<kbd>⇧⌘1</kbd>，菜单栏里也有）先冻结所有屏幕，再在静止的画面上框选：往任意方向拖，或者单击选中鼠标下的窗口。松手后选区留在原地，拖控制点改大小，在里面拖动可以平移；选区右下角外侧是工具栏「保存、复制、钉图、识别文字、关闭」。<kbd>↵</kbd> 或在选区里双击复制，<kbd>⌘C</kbd> 复制，<kbd>⌘S</kbd> 保存（另存为面板，默认在设置里的截图目录），<kbd>Esc</kbd> 退出，右键取消选区（再按一次退出）。复制、保存后有「已复制」「已保存」提示。图片保持屏幕的原始像素分辨率和色彩配置。「钉图」把选区原地变成一张置顶的浮动图片：可以拖到任意位置，鼠标移上去出现复制 / 保存 / 识别文字 / 关闭，按 <kbd>Esc</kbd> 或双击关闭，可以钉很多张。快捷键在「设置 › 截图」里改。原来的「截图到剪贴板」「截图并保存」命令打开同一个界面（后者回车是保存），指向它们的最近使用和快捷键照常可用。
- 「截图识别文字」（<kbd>⇧⌘2</kbd>）用同样的冻结画面，松开鼠标立即识别。结果显示在选区旁边的浮窗里（先显示「识别中…」），标题如「识别到 2 行 · 中文」，可以复制（<kbd>↵</kbd>）、翻译（<kbd>⌘T</kbd>）、打开二维码链接（<kbd>⌘O</kbd>）、关闭（<kbd>Esc</kbd>）。非空的文字仍会自动复制，窗口里写明；什么都没识别到时也明确说出来。

#### 修复

- 面板收起期间执行的动作，结果（没有权限的提示、出错说明）弹出后不再一闪而过。面板重新出现后，别的进程才把焦点还回来时，面板会把焦点要回来，而不是收起。「截图」「截图识别文字」看起来没反应就是这个原因。
- 搜「截图」「jt」「screenshot」时「截图」重新排第一，即使你更常用「截图识别文字」。

## [0.4.0] - 2026-11-10

### Added

- Automatic updates. With "Automatically check for updates" on (Settings › General), Helmp checks once a day for a new version, first at Qiniu (`blog.peterchen97.cn`, reachable from mainland China) and then GitHub Releases. "Check for Updates…" in the menu bar, the panel command "Check for Helmp Updates" and the button in Settings open Settings › About and check right away; the result or the reason it failed is shown there. When a version is found the menu item reads "Update to x.y.z…", and About shows the release notes and a "Download and Install" button. Nothing is downloaded before you click it. Helmp then checks the download's size and SHA-256, its code signature, that it comes from the same Developer ID team and that Gatekeeper accepts it, quits, swaps itself and reopens. When it can't replace itself (not in Applications, or no write permission) it downloads the dmg for you instead. `helmp update check` / `helmp update install [--yes]` do the same from the command line. See [docs/updates.md](docs/updates.md).

### Changed

- Plugin commands that take input (flomo, Quick Search's `gh` / `npm`…, list commands) and MCP tools with arguments no longer take what you type in the main search, so a search can't trigger them by accident: typing `flomo hello` or `gh rust` only lists the command. Press Tab (or Return) on it to enter the command's own scope: a tag with the plugin's name appears in the search bar, the flomo form gets the cursor, `gh` takes the search terms; Esc, or Backspace when empty, goes back. `helmp://plugin/…?q=` opens the panel inside that scope. `helmp query` / `helmp run` take `--scope <id>`, and agents get a `scope` from `helmp_search` to pass to `helmp_search` / `helmp_run`.

### Fixed

- Chinese and other input methods compose again in the panel, and ABC keeps working. The panel was a non-activating panel; macOS doesn't start an input-method session for those, so Doubao, Apple Pinyin and others typed raw letters. The panel now activates Helmp when it opens (like Alfred and Raycast) and hands focus back to the previous app when it closes; paste-style actions wait for that before sending ⌘V. Verified with real key events for Apple Pinyin, Doubao and ABC, in the search box and the flomo form; `script/ime-check.sh` repeats the check.
- Opening Helmp yourself (or opening it again while it runs) now shows the panel directly instead of a "Helmp is running" card; first launch still shows onboarding.
- Opening the panel from another Helmp window no longer makes it flash and disappear: a momentary focus hop between windows is ignored (the panel hides only if it is still in the background 150 ms later).
- Apps bundled inside Xcode (Device Hub, Instruments, Accessibility Inspector, FileMerge, Simulator…) are found, like in Spotlight.
- Spaces and hyphens no longer matter in names: `device hub` finds DeviceHub, `devicehub` finds "Device Hub".
- Long bookmark titles no longer match unrelated queries through loose letter-order matching.

### 简体中文

#### 新增

- 自动更新。打开「设置 › 通用 › 自动检查更新」后，Helmp 每天检查一次新版本，先查七牛（`blog.peterchen97.cn`，国内可直连），再查 GitHub Releases。菜单栏「检查更新…」、面板命令「检查 Helmp 更新」和设置里的按钮会打开「设置 › 关于」并立即检查，结果或失败原因显示在那里。发现新版本时菜单项变成「更新到 x.y.z…」，关于页显示更新说明和「下载并安装」按钮，点之前不下载任何东西。之后 Helmp 校验下载内容的大小和 SHA-256、代码签名、是否出自同一个 Developer ID 团队、Gatekeeper 是否放行，再退出、替换并重新打开。无法原地替换时（不在「应用程序」里、或没有写权限）改为替你下载 dmg。命令行用 `helmp update check` / `helmp update install [--yes]`。见 [docs/updates.zh-CN.md](docs/updates.zh-CN.md)。

#### 变更

- 接受输入的插件命令（flomo、快捷搜索的 `gh` / `npm`…、列表命令）和带参数的 MCP 工具，不再接收全局搜索里打的字，日常搜索不会误触发：输入 `flomo 你好`、`gh rust` 只列出这个命令。在它上面按 Tab（或回车）进入命令自己的范围：搜索栏出现插件名标签，flomo 光标直接进表单，`gh` 接收搜索词；Esc、或输入为空时按 ⌫ 返回。`helmp://plugin/…?q=` 打开面板直接进入这个范围。`helmp query` / `helmp run` 支持 `--scope <id>`，agent 从 `helmp_search` 拿到 `scope`，再交给 `helmp_search` / `helmp_run`。

#### 修复

- 面板里中文等输入法恢复组字，ABC 也照常可用。原因是面板是「非激活面板」，macOS 不为它建立输入法会话，豆包、系统拼音等只会原样上屏字母。现在唤起时激活 Helmp（与 Alfred、Raycast 一致），收起时把焦点还给原来的 App，粘贴类动作发 ⌘V 前会等焦点回去。已用真实按键验证系统拼音、豆包、ABC，覆盖搜索框和 flomo 表单；`script/ime-check.sh` 可重复这项检查。
- 手动打开 Helmp（或在运行中再次打开）直接唤起面板，不再弹「Helmp 已在运行」卡片；首次启动仍走引导。
- 从 Helmp 的其他窗口唤起面板不再一闪就消失：忽略窗口之间瞬时的焦点跳动（150 ms 后仍在后台才收起）。
- 能搜到 Xcode 里自带的工具（Device Hub、Instruments、Accessibility Inspector、FileMerge、Simulator 等），和 Spotlight 一致。
- 名字里的空格、连字符不再影响匹配：`device hub` 能找到 DeviceHub，`devicehub` 也能找到「Device Hub」。
- 很长的书签标题不再靠「字母按顺序出现」的模糊匹配命中无关查询。

## [0.3.0] - 2026-11-10

### Added

- **Plugin Center**: install reviewed plugins from [PeterChen1997/helmp-plugins](https://github.com/PeterChen1997/helmp-plugins) in Settings › Plugins, with `helmp plugins install <id>`, or from the landing page (`helmp://install-plugin?id=…`). Every file's SHA-256 is checked, installs are atomic, and installed plugins stay off until you approve their permissions. Settings shows when an update is available. See [docs/plugin-center.md](docs/plugin-center.md).
- `helmp plugins submit <folder>` opens a pull request to the Plugin Center with your `gh` account. It only explains what it will do unless you add `--yes`. `helmp plugins validate --json` prints the result as JSON.
- Manifests can declare `license`.
- **Coding agents can build and operate Helmp** (`helmp mcp`, an MCP server): Claude Code, Codex or Cursor can scaffold, validate, install and dry-run plugins from a plain request, ask you before submitting them to the Plugin Center, and search or run Helmp commands. Anything with side effects asks you in Helmp first (Return allows, Esc denies, 60 s timeout); clipboard history and session transcripts stay private by default. Connect an agent in Settings › Agents or with `helmp mcp install claude|codex|cursor` (configs are backed up first). See [docs/mcp.md](docs/mcp.md).
- **MCP servers in the launcher** (Settings › MCP, `helmp mcp-client`): add servers from a curated list, by pasting JSON, or by importing (read-only) from Claude Code, Codex and Cursor; their tools become launcher commands with forms generated from the input schema, destructive tools ask first, secrets stay in the Keychain. Plugins can bundle MCP servers with `mcpServers`. See [docs/mcp-client.md](docs/mcp-client.md).

### Changed

- The panel is smaller and better proportioned: 760 × 480 instead of 880 × 540, with a 330 pt list column.
- Opening Helmp yourself shows a welcome page with the shortcut to open it (also when you open it again while it runs; not when it starts at login).
- Results: a single click selects and shows details, a double click runs; a double click on a clipboard item copies it instead of pasting.

### Fixed

- Typing in the panel with ABC and other keyboard layouts: the panel's first responder was GPUI's container view, which gets no text input context, so keys arrived but no text was inserted.
- ⌘Space (or any shortcut) held by another launcher such as HapiGo can now be saved: Helmp names the app that probably holds it and takes the shortcut over automatically once that app lets go.
- Vision OCR requests run one at a time, which avoids sporadic recognition errors under load.

### 简体中文

#### 新增

- **插件中心**：在「设置 › 插件」里、用 `helmp plugins install <id>`，或者在落地页上（`helmp://install-plugin?id=…`）安装经过审核的插件（来自 [PeterChen1997/helmp-plugins](https://github.com/PeterChen1997/helmp-plugins)）。每个文件都核对 SHA-256，安装是原子的，装好的插件在你确认权限前保持停用。有新版本时设置页会提示。见 [docs/plugin-center.zh-CN.md](docs/plugin-center.zh-CN.md)。
- `helmp plugins submit <文件夹>` 用你的 `gh` 账号向插件中心开 PR；不加 `--yes` 只说明将要做什么。`helmp plugins validate --json` 以 JSON 输出结果。
- 清单可以声明 `license`。
- **Coding agent 能开发和操作 Helmp**（`helmp mcp`，MCP 服务）：Claude Code、Codex、Cursor 可以按一句需求新建、校验、安装、演练插件，提交到插件中心前先问你，也能搜索和执行 Helmp 的命令。有副作用的操作先在 Helmp 里问你（回车允许、Esc 拒绝、60 秒超时）；剪贴板历史和会话记录默认不给。在「设置 › Agent」或用 `helmp mcp install claude|codex|cursor` 连接（改配置前先备份）。见 [docs/mcp.zh-CN.md](docs/mcp.zh-CN.md)。
- **启动器里用 MCP 服务器**（「设置 › MCP」、`helmp mcp-client`）：从精选列表、粘贴 JSON，或只读导入 Claude Code / Codex / Cursor 里的配置添加；它们的工具变成启动器命令，按参数自动生成表单，破坏性工具先确认，密钥只存钥匙串。插件可以用 `mcpServers` 自带 MCP 服务器。见 [docs/mcp-client.zh-CN.md](docs/mcp-client.zh-CN.md)。

#### 变更

- 面板缩小、比例更协调：880 × 540 改为 760 × 480，列表栏 330。
- 手动打开 Helmp 时显示欢迎页，写明唤起快捷键（运行中再次打开也会显示；登录时自动启动不弹）。
- 结果列表：单击选中看详情，双击执行；剪贴板条目双击是复制，不是粘贴。

#### 修复

- 用 ABC 等键盘布局时面板里打不了字：第一响应者是 GPUI 外层的容器视图，没有文字输入上下文，按键收到了却插不进字。
- 被 HapiGo 等其他启动器占着的 ⌘Space（或任何快捷键）现在可以保存：提示里点名可能占用的应用，对方让出后自动接管。
- Vision 识别串行执行，避免负载高时偶发识别失败。

## [0.2.0] - 2026-11-10

### Added

- **Files and recent files** (`f ` / `file ` / `文件 `): Spotlight file search plus files used in the last 30 days, matched by pinyin. A few results also appear in the main search; folders to search and exclude are set in Settings › Extensions › File Search.
- **System Settings panes**: open any pane of System Settings by name or pinyin, including the individual Privacy & Security pages.
- **System toggles**: Keep Awake (with a duration such as `2h`, stopped when Helmp quits), volume, mute / unmute, show or hide hidden files, eject all disks. Hidden files and eject confirm first.
- **Browser bookmarks** (`bm ` / `书签 `): Chrome, Edge, Brave, Arc (every profile) and Safari. Safari needs Full Disk Access, and Helmp says so when it's missing.
- **Dictionary** (`define ` / `dict ` / `d ` / `词典 ` / `查 `): offline lookups in the macOS dictionaries.
- **Units and currency** in the calculator: `10 km to mi`, `3斤`, `100 usd to cny`. Exchange rates are the ECB's daily reference rates, cached in `fx.json` so conversion works offline.
- **Time, time zones and timestamps**: `now`, `time tokyo`, Unix timestamps, `3pm 北京 in 纽约`, `in 3 days`, `next friday`. Time zone rules are built in.
- **Developer tools** (`dev ` / `开发 `): UUID, password, hashes, Base64, URL encoding, JSON, naming styles, number bases, JWT decoding, placeholder text, local and public IP.
- **Emoji and symbols** (`emoji ` / `表情 ` / `符号 `, or `:xiao` in the main search), with pinyin search, skin tones and recently used first.
- **Color picker and conversion**: pick a color on screen, or type HEX / `rgb()` / `hsl()`, and copy it as HEX, RGB, HSL, OKLCH, SwiftUI or NSColor.
- **Window management**: 18 layouts (halves, quarters, thirds, two-thirds, maximize, almost maximize, center, restore, next display) for the window you were using. Needs Accessibility.
- **Processes and ports** (`kill ` / `进程 ` / `ps `, `port 3000`): quit or force quit (after confirming) a process, and find what is listening on a port.
- **Snippets** (`sn ` / `片段 `): placeholders (`{date}`, `{time}`, `{clipboard}`, `{uuid}`, `{cursor}`, `{argument}`), a new Settings › Snippets page, and import from Raycast and Alfred.
- **Clipboard pinning and sequential paste**: pinned items stay on top and are never removed by retention; paste everything from an item to the latest in copy order.
- **Plugins**: declarative `plugin.json` manifests with open, http, script, copy and paste actions, forms, preferences with secrets in the Keychain, and script-backed lists in Alfred Script Filter JSON. A plugin's permissions are shown before you turn it on, and a plugin that asks for more after an update turns itself off until you confirm again.
- **Settings › Plugins**: turn plugins on and off, edit preferences, open the plugins folder, reload, create a new plugin from a template, open the developer docs.
- **Bundled plugins**: flomo, Quick Search (`gh`, `npm`, `crates`, `mdn`, `gt`, `zhihu`, `bili`, `xhs`) and Obsidian quick capture.
- `helmp plugins` and `helmp plugins validate <folder>` on the command line, and the `helmp://plugin/<plugin id>/<command id>` deep link.
- Plugin developer docs: [docs/plugins.md](docs/plugins.md), [docs/plugins.zh-CN.md](docs/plugins.zh-CN.md) and the JSON Schema [docs/plugin-schema.json](docs/plugin-schema.json).
- An end-to-end test suite (`tests/e2e_*.rs`) that runs the real binary in an isolated environment with `HELMP_DRY_RUN=1`. Every action that changes the user's environment now goes through one dry-run switch (`src/effects.rs`), so tests never touch the real clipboard, Keychain, windows, processes or network.

### Fixed

- Screenshot OCR results no longer squeeze the recognized text into two lines in the detail pane.
- For polyphonic characters, a match on a rare reading now ranks below a match on the common reading in the same tier.

### 简体中文

#### 新增

- **文件与最近文件**（`f ` / `file ` / `文件 `）：用 Spotlight 搜文件，加上最近 30 天用过的文件（支持拼音）。全局搜索里也会混入少量结果；搜索范围和排除的目录在「设置 › 扩展 › 文件搜索」里设置。
- **系统设置面板**：按名字或拼音直接打开系统设置的任意一页，「隐私与安全性」下的各个子页也能直达。
- **系统开关**：防休眠（可带时长，比如 `2h`，Helmp 退出时一起停止）、音量、静音 / 取消静音、显示或隐藏隐藏文件、弹出所有磁盘。显示隐藏文件和弹出磁盘会先确认。
- **浏览器书签**（`bm ` / `书签 `）：Chrome、Edge、Brave、Arc（每个 profile）和 Safari。Safari 需要「完全磁盘访问」权限，没有时会明确说明。
- **词典**（`define ` / `dict ` / `d ` / `词典 ` / `查 `）：用 macOS 自带词典离线查词。
- 计算器支持**单位与汇率换算**：`10 km to mi`、`3斤`、`100 usd to cny`。汇率用欧洲央行（ECB）每日参考汇率，缓存在 `fx.json`，离线也能换算。
- **时间、时区与时间戳**：`now`、`time tokyo`、Unix 时间戳、`3pm 北京 in 纽约`、`in 3 days`、`next friday`。时区规则内置。
- **开发工具**（`dev ` / `开发 `）：UUID、密码、哈希、Base64、URL 编解码、JSON、命名风格、进制转换、JWT 解码、假文、本机与公网 IP。
- **Emoji 与符号**（`emoji ` / `表情 ` / `符号 `，或在全局搜索里输入 `:xiao`）：支持拼音搜索、选肤色，最近用过的排在前面。
- **取色器与颜色转换**：从屏幕上取色，或输入 HEX / `rgb()` / `hsl()`，以 HEX、RGB、HSL、OKLCH、SwiftUI、NSColor 写法复制。
- **窗口管理**：18 种布局（半屏、四角、三分之一、三分之二、最大化、几乎最大化、居中、恢复、移到下一个显示器），作用于你刚才在用的窗口。需要辅助功能权限。
- **进程与端口**（`kill ` / `进程 ` / `ps `，`port 3000`）：退出或（确认后）强制退出进程，查出谁在监听某个端口。
- **文本片段**（`sn ` / `片段 `）：支持占位符（`{date}`、`{time}`、`{clipboard}`、`{uuid}`、`{cursor}`、`{argument}`），新增「设置 › 片段」，可从 Raycast 和 Alfred 导入。
- **剪贴板置顶与合并粘贴**：置顶的条目排在最前、不受保留天数清理；可以把从某条到最新的几条按复制顺序合并粘贴。
- **插件**：声明式的 `plugin.json` 清单，支持 open、http、script、copy、paste 动作，表单，偏好设置（密钥只存在钥匙串里），以及由脚本输出 Alfred Script Filter JSON 的列表。启用插件前会先列出它的权限；插件更新后要更多权限时会自动停用，等你再次确认。
- **设置 › 插件**：启用 / 停用插件、填写偏好设置、打开插件文件夹、重新加载、从模板新建插件、打开开发者文档。
- **自带插件**：flomo、快捷搜索（`gh`、`npm`、`crates`、`mdn`、`gt`、`zhihu`、`bili`、`xhs`）和 Obsidian 快速记录。
- 命令行新增 `helmp plugins` 和 `helmp plugins validate <目录>`，深链接新增 `helmp://plugin/<插件 id>/<命令 id>`。
- 插件开发文档：[docs/plugins.zh-CN.md](docs/plugins.zh-CN.md)、[docs/plugins.md](docs/plugins.md)，以及 JSON Schema [docs/plugin-schema.json](docs/plugin-schema.json)。
- 端到端测试（`tests/e2e_*.rs`）：在隔离环境里以 `HELMP_DRY_RUN=1` 运行真实的可执行文件。所有会改动用户环境的动作都统一经过一个演练开关（`src/effects.rs`），测试不会碰真实的剪贴板、钥匙串、窗口、进程和网络。

#### 修复

- 截图识别的详情里，识别出的文字不再被挤成两行。
- 多音字按生僻读音命中时，排在同一档按常用读音命中的结果之后。

## [0.1.0] - 2026-11-10

The first public build, signed with a Developer ID and notarized by Apple. Requires macOS 15 Sequoia or later.

### Added

- App, command and file search with pinyin and pinyin-initial matching.
- Clipboard history, opened directly with <kbd>⌘⇧V</kbd>.
- Screenshot OCR with <kbd>⌘⇧2</kbd>: keeps paragraphs and reads QR codes.
- Translate with <kbd>⌥⇧T</kbd>: prefills the selection, translates as you type, and uses your own model.
- Claude Code / Codex sessions waiting on you, with <kbd>⌃⌥A</kbd>, and a jump back to them.
- Calculator, web search fallback, and system commands that confirm before doing anything destructive.
- `helmp://` deep links and a bilingual interface (Chinese and English).
- All shortcuts can be changed in Settings › Extensions, with conflict warnings while you record.

### Changed

- The panel's search field is a plain text field and no longer switches the input method.
- Opening Translate puts the focus in the text box below.

### Fixed

- API keys saved by an older dev build may not be readable by the signed build. Helmp now explains why, and saving the key again in Settings › Models deletes the old Keychain item before creating a new one.

### 简体中文

Helmp 的第一个公开构建：已用 Developer ID 签名并通过 Apple 公证。需要 macOS 15 Sequoia 或更高版本。

#### 新增

- 搜索应用、命令和文件，支持拼音和拼音首字母。
- 剪贴板历史，<kbd>⌘⇧V</kbd> 直接打开。
- 截图识别文字（OCR），<kbd>⌘⇧2</kbd>：保留分段，能识别二维码。
- 翻译，<kbd>⌥⇧T</kbd>：选中的文字会自动带入；输入时实时翻译，翻译用的是你自己配置的模型。
- 查看正在等你回复的 Claude Code / Codex 会话，<kbd>⌃⌥A</kbd>，可以一键跳回对应会话。
- 计算器、网页搜索、系统命令（危险操作会先让你确认）。
- 支持 `helmp://` 深链接；中英双语界面。
- 所有快捷键都可以在「设置 › 扩展」里修改，录制时会提示冲突。

#### 变更

- 面板搜索框是普通输入框，不再自动切换输入法。
- 进入翻译后，焦点直接落在下方的文本框里。

#### 修复

- 旧的开发版存在钥匙串里的 API Key，正式签名的版本可能读不出来。现在会说明原因；到「设置 › 模型」重新保存一次 Key，会先删掉旧的钥匙串条目再新建。

[Unreleased]: https://github.com/PeterChen1997/helmp/compare/v0.4.40...HEAD
[0.4.40]: https://github.com/PeterChen1997/helmp/compare/v0.4.39...v0.4.40
[0.4.39]: https://github.com/PeterChen1997/helmp/compare/v0.4.38...v0.4.39
[0.4.38]: https://github.com/PeterChen1997/helmp/compare/v0.4.37...v0.4.38
[0.4.37]: https://github.com/PeterChen1997/helmp/compare/v0.4.36...v0.4.37
[0.4.36]: https://github.com/PeterChen1997/helmp/compare/v0.4.35...v0.4.36
[0.4.35]: https://github.com/PeterChen1997/helmp/compare/v0.4.34...v0.4.35
[0.4.34]: https://github.com/PeterChen1997/helmp/compare/v0.4.33...v0.4.34
[0.4.33]: https://github.com/PeterChen1997/helmp/compare/v0.4.32...v0.4.33
[0.4.32]: https://github.com/PeterChen1997/helmp/compare/v0.4.31...v0.4.32
[0.4.31]: https://github.com/PeterChen1997/helmp/compare/v0.4.30...v0.4.31
[0.4.30]: https://github.com/PeterChen1997/helmp/compare/v0.4.29...v0.4.30
[0.4.29]: https://github.com/PeterChen1997/helmp/compare/v0.4.28...v0.4.29
[0.4.28]: https://github.com/PeterChen1997/helmp/compare/v0.4.27...v0.4.28
[0.4.27]: https://github.com/PeterChen1997/helmp/compare/v0.4.26...v0.4.27
[0.4.26]: https://github.com/PeterChen1997/helmp/compare/v0.4.25...v0.4.26
[0.4.25]: https://github.com/PeterChen1997/helmp/compare/v0.4.24...v0.4.25
[0.4.24]: https://github.com/PeterChen1997/helmp/compare/v0.4.23...v0.4.24
[0.4.23]: https://github.com/PeterChen1997/helmp/compare/v0.4.22...v0.4.23
[0.4.22]: https://github.com/PeterChen1997/helmp/compare/v0.4.21...v0.4.22
[0.4.21]: https://github.com/PeterChen1997/helmp/compare/v0.4.20...v0.4.21
[0.4.20]: https://github.com/PeterChen1997/helmp/compare/v0.4.19...v0.4.20
[0.4.19]: https://github.com/PeterChen1997/helmp/compare/v0.4.18...v0.4.19
[0.4.18]: https://github.com/PeterChen1997/helmp/compare/v0.4.17...v0.4.18
[0.4.17]: https://github.com/PeterChen1997/helmp/compare/v0.4.16...v0.4.17
[0.4.16]: https://github.com/PeterChen1997/helmp/compare/v0.4.15...v0.4.16
[0.4.15]: https://github.com/PeterChen1997/helmp/compare/v0.4.14...v0.4.15
[0.4.14]: https://github.com/PeterChen1997/helmp/compare/v0.4.13...v0.4.14
[0.4.13]: https://github.com/PeterChen1997/helmp/compare/v0.4.12...v0.4.13
[0.4.12]: https://github.com/PeterChen1997/helmp/compare/v0.4.11...v0.4.12
[0.4.11]: https://github.com/PeterChen1997/helmp/compare/v0.4.10...v0.4.11
[0.4.10]: https://github.com/PeterChen1997/helmp/compare/v0.4.9...v0.4.10
[0.4.9]: https://github.com/PeterChen1997/helmp/compare/v0.4.8...v0.4.9
[0.4.8]: https://github.com/PeterChen1997/helmp/compare/v0.4.7...v0.4.8
[0.4.7]: https://github.com/PeterChen1997/helmp/compare/v0.4.5...v0.4.7
[0.4.5]: https://github.com/PeterChen1997/helmp/compare/v0.4.4...v0.4.5
[0.4.4]: https://github.com/PeterChen1997/helmp/compare/v0.4.3...v0.4.4
[0.4.3]: https://github.com/PeterChen1997/helmp/compare/v0.4.2...v0.4.3
[0.4.2]: https://github.com/PeterChen1997/helmp/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/PeterChen1997/helmp/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/PeterChen1997/helmp/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/PeterChen1997/helmp/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/PeterChen1997/helmp/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/PeterChen1997/helmp/releases/tag/v0.1.0
