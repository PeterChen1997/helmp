# docs/images

Images used by `README.md` and `README.zh-CN.md`. / `README.md` 与 `README.zh-CN.md` 引用的图片。

| File / 文件 | Used for / 用途 |
|---|---|
| `icon-256.png` | App icon at the top of both READMEs (256 × 256, same artwork as `resources/AppIcon-1024.png`) / 两份 README 顶部的 App 图标（256 × 256，与 `resources/AppIcon-1024.png` 同一张图） |
| `screenshot-home.png` | Main search: one line on an empty query, and the same panel grown downward after typing (`safari`) / 根搜索：空输入时只有一行，打字（`safari`）后同一个面板向下展开 |
| `screenshot-agents.png` | Agent sessions scope (`ag `) with the detail pane showing the last message / Agent 会话范围（`ag `），右侧详情显示最后一条消息 |
| `screenshot-clipboard.png` | Clipboard history scope (`cb `) with day groups and the type filter / 剪贴板历史范围（`cb `），带按天分组和类型筛选 |
| `screenshot-ocr.png` | Text and QR code recognized from an image file (`ocr /path/to/image.png`) / 从图片文件识别出的文字和二维码（`ocr /path/to/image.png`） |
| `screenshot-translate.png` | Translate scope with a translation and the caption line (model · languages · time) / 翻译范围，显示译文和下方的「模型 · 语言 · 耗时」小字 |

## How the screenshots were made / 截图是怎么来的

They are real renders of the Helmp panel at its current size (720 pt wide; 520 pt tall in extensions, as tall as its results in the main search; English UI, light appearance), filled with sample data only: a throwaway `HELMP_DATA_DIR`, `HOME`, `CLAUDE_CONFIG_DIR` and `CODEX_HOME`, `HELMP_DRY_RUN=1`, a seeded `clipboard.sqlite` with clipboard capture turned off, and a local mock Ollama for Translate. Each image is 1440 px wide: the panel floats over a generated wallpaper (no third-party images), the wallpaper behind the panel is blurred to suggest the system's Liquid Glass (off-screen renders can't capture the real, OS-composited material), and the panel gets its 26 pt rounded corners, a top highlight, a hairline edge and a soft shadow. / 都是 Helmp 面板在当前尺寸（宽 720 pt；扩展里高 520 pt，根搜索按结果长高）下的真实渲染（英文界面、浅色外观），只用示例数据：临时的 `HELMP_DATA_DIR`、`HOME`、`CLAUDE_CONFIG_DIR` 和 `CODEX_HOME`，`HELMP_DRY_RUN=1`，预先写好的 `clipboard.sqlite`（剪贴板采集关闭），翻译走本地的假 Ollama。每张宽 1440 px：面板浮在一张程序生成的壁纸上（不含第三方图片），面板背后的壁纸做了模糊，示意系统的液态玻璃（离屏渲染拍不到系统合成的真实材质）；面板按 26 pt 圆角裁边，加了顶部高光、发丝描边和柔和投影。

The landing page (`site/`) uses the same renders differently: `site/assets/shots/*.webp|png` are the panel's content layer only (with transparency), and the page blurs its own wallpaper behind them with CSS `backdrop-filter`, in light and dark and in both languages. / 落地页（`site/`）用的是同一批渲染的另一种加工：`site/assets/shots/*.webp|png` 只有面板的内容层（带透明度），模糊由页面用 CSS `backdrop-filter` 对自己的壁纸实时完成，浅色、深色、中英文各一套。

macOS screen capture needs the Screen Recording permission even for an app's own windows, so the panel is rendered off screen by GPUI instead: build with `cargo build --release --features readme-shots`, then run the GUI self-test with `HELMP_SNAPSHOT_DIR=<dir>` and a `snap:<name>` token in `HELMP_SELF_TEST_KEYS` (`wait:<seconds>` waits for slow steps such as OCR). The self-test panel stays off screen and never takes keyboard focus. GPUI only draws the content layer, not the system frosted glass, so the glass is composited afterwards (see above). Settings pages: also set `HELMP_SELF_TEST_SETTINGS=<page>` (e.g. `Plugins`); the Settings window opens off screen without activating Helmp, and `click:<x>,<y>` / `scroll:<x>,<y>,<dy>` tokens drive it. / macOS 截屏连 App 自己的窗口都要「录屏」权限，所以改由 GPUI 离屏渲染：用 `cargo build --release --features readme-shots` 编译，跑图形自检时设 `HELMP_SNAPSHOT_DIR=<目录>`，在 `HELMP_SELF_TEST_KEYS` 里放 `snap:<名字>`（慢操作如 OCR 用 `wait:<秒>` 等一下）。自检面板在屏幕外，不抢键盘焦点。GPUI 只画内容层、不含系统毛玻璃，所以毛玻璃是事后合成的（见上）。设置页：再设 `HELMP_SELF_TEST_SETTINGS=<页面>`（如 `插件`），设置窗口在屏幕外打开、不激活 Helmp，`click:<x>,<y>`、`scroll:<x>,<y>,<dy>` 可以点击和滚动。

When you retake them: use sample data only (no real clipboard contents, file paths, project names, API keys or agent conversations), keep the English UI, and keep each file under about 500 KB. / 重拍时：只用示例数据（不要出现真实的剪贴板内容、文件路径、项目名、API Key 或 Agent 对话），保持英文界面，单个文件尽量控制在 500 KB 以内。
