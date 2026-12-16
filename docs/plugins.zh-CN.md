# 插件

[English](plugins.md)

Helmp 的插件是一个文件夹，里面有一份 `plugin.json` 清单。大多数集成其实就是「填个表单 → 发一个 HTTP 请求」或者「关键词 → 打开一个网址」，清单把这些写成声明，不用写代码。需要逻辑时，命令可以运行插件目录里的脚本；列表命令可以把脚本输出的条目显示成结果列表。

Raycast 格式的[脚本命令](scripts.zh-CN.md)照常可用。一次性的小脚本用脚本命令就够了；需要偏好设置、密钥、表单、多个命令，或者想整个文件夹分享给别人时，写成插件。

- [插件放在哪](#插件放在哪)
- [教程：从零写一个 flomo 插件](#教程从零写一个-flomo-插件)
- [清单字段参考](#清单字段参考)
- [模板语法](#模板语法)
- [权限](#权限)
- [列表命令（脚本输出协议）](#列表命令)
- [App 切换条](#app-切换条)
- [测试插件](#测试插件)
- [深链接](#深链接)

## 插件放在哪

| 类型 | 位置 | 默认 |
|---|---|---|
| 自带 | 编译进 Helmp（flomo、Obsidian、快捷搜索），只读；源文件在 [`resources/plugins/`](../resources/plugins)，也是现成的示例 | 启用，可以停用 |
| 你的 | `~/Library/Application Support/Helmp/plugins/<文件夹>/plugin.json` | 停用，你确认后才启用 |

在「设置 › 插件」里管理（也可以在 Helmp 里输入「插件管理」）。这一页列出内置功能、自带插件和你的插件，显示版本、作者、权限和出错原因，顶部有「打开插件文件夹」「重新加载」「新建插件」（生成一个能直接用的模板并在访达中显示）和「开发者文档」。

Helmp 每 3 秒检查一次插件文件夹，文件有变化就重新加载。校验不通过的插件会留在列表里，标成「出错」并写明原因，不会被悄悄跳过。

启用你自己的插件前，Helmp 先列出它能做什么（[权限](#权限)）。之后如果你改了清单、让它需要更多权限（多了一个主机名、开始运行脚本……），插件会自动变成「权限或内容有变化，待确认」，等你重新确认才生效。直接在插件目录里改脚本不受影响；会运行代码的插件经更新或 `helmp_plugin_install` 换上新的一份时，同样要你重新确认。

### 插件数据

不要把数据存在插件目录里：从插件中心或插件源更新时，整个插件目录会被替换。脚本、列表脚本和插件带的本地 MCP 服务器都能拿到环境变量 `HELMP_PLUGIN_DATA_DIR`，指向 `~/Library/Application Support/Helmp/plugin-data/<id>/`。第一次用到时自动创建，更新和重装都不会动它。在设置里卸载插件时，Helmp 会问要不要一并删掉它的数据（命令行：`helmp plugins uninstall <id> [--delete-data]`）。

## 教程：从零写一个 flomo 插件

[flomo](https://flomoapp.com) 给会员提供一个专属的记录 API：向 `https://flomoapp.com/iwh/<token>/<secret>/` 发 `POST`、正文为 JSON `{"content": "…"}`，就会新建一条 MEMO，正文里的 `#标签` 就是标签。整条地址本身就是密钥。Helmp 已经自带了这个插件；自己写一遍只要五分钟，清单的大部分写法都会用到。

**1. 建文件夹。** 在「设置 › 插件」点「打开插件文件夹」，新建文件夹 `com.example.flomo`，在里面放一个 `plugin.json`：

```json
{
  "schemaVersion": 1,
  "id": "com.example.flomo",
  "name": "我的 flomo",
  "version": "0.1.0",
  "author": "你",
  "icon": "feather",
  "tint": "green",
  "commands": []
}
```

`id` 用反向域名（`com.你的名字.插件名`），全小写。`icon` 写任意 [Lucide](https://lucide.dev/icons) 图标名，或者插件目录里的 `.png`。

**2. 声明密钥。** webhook 地址是凭据，声明成 `secret` 类型的偏好设置。secret 只存在 macOS 钥匙串（服务名 `dev.helmp.plugins`，账户 `<插件 id>/<偏好设置 id>`），不进 `config.json`，出现在提示信息里时会被打码成 `••••`。因为整条地址来自偏好设置，Helmp 事先不知道它指向哪个主机，所以要写明允许的主机名：

```json
"preferences": [
  {
    "id": "webhook",
    "type": "secret",
    "title": { "en": "Webhook URL", "zh-Hans": "记录 API 地址" },
    "placeholder": "https://flomoapp.com/iwh/xxxx/yyyy/",
    "required": true,
    "allowedHosts": ["flomoapp.com"]
  }
]
```

**3. 写命令。** 一个只有多行文本框的表单，加一个 `http` 动作：

```json
"commands": [
  {
    "id": "memo",
    "title": { "en": "Save to flomo", "zh-Hans": "记到 flomo" },
    "keywords": ["flomo", "浮墨"],
    "form": [
      { "id": "content", "type": "textarea", "label": { "en": "Memo", "zh-Hans": "内容" }, "required": true, "default": "{{query}}" }
    ],
    "action": {
      "type": "http",
      "method": "POST",
      "url": "{{pref.webhook}}",
      "json": { "content": "{{form.content}}" },
      "success": { "jsonPath": "code", "equals": 0, "optional": true },
      "message": { "en": "Saved to flomo", "zh-Hans": "已记录" },
      "errorPath": "message"
    }
  }
]
```

- `default: "{{query}}"`：进入命令范围时带着的文字（[深链接](#深链接)的 `q`，或在范围里的搜索框打的字）会预先填进表单。
- `json` 是真正的 JSON，里面每个字符串都是模板；引号、换行由 Helmp 转义，不用操心。会自动加上 `Content-Type: application/json`。
- `success`：状态码是 2xx，并且响应里如果有 `code` 字段，它要等于 `0`，才算成功。其他情况一律作为错误显示（带上服务端的 `message`），绝不会显示成「已记录」。

**4. 检查。**

```bash
helmp plugins validate ~/Library/Application\ Support/Helmp/plugins/com.example.flomo
# OK com.example.flomo 0.1.0 (1 个命令)
# 权限：
#   - 访问网络：flomoapp.com（地址来自偏好设置 webhook）
```

**5. 启用。** 「设置 › 插件 › 我的插件」：打开开关，看一遍权限，点「允许并启用」。点这一行展开，粘贴你的 webhook 地址。然后在 Helmp 里输入 `flomo`、按 <kbd>Tab</kbd>：搜索栏左侧出现「My flomo」标签，光标已经在表单里，写完按 <kbd>↵</kbd> 就记下了。

## 清单字段参考

`docs/plugin-schema.json` 是给编辑器补全用的 JSON Schema（在清单里写 `"$schema": "https://raw.githubusercontent.com/PeterChen1997/helmp/HEAD/docs/plugin-schema.json"` 或本地路径）。以 `helmp plugins validate` 的结果为准。不认识的字段一律报错，拼错的字段名能被发现。顶层、偏好设置、命令和表单字段里可以写 `"$comment"` 做注释。

文案类字段（`name`、`title`……）可以是普通字符串，也可以是 `{"en": "…", "zh-Hans": "…"}`；必须有 `en`，缺中文时用它。

### 顶层

| 字段 | 必填 | 说明 |
|---|---|---|
| `schemaVersion` | 是 | `1` |
| `id` | 是 | 反向域名，小写字母、数字、`-`，全局唯一；不能和自带插件重名 |
| `name`、`description` | `name` 必填 | 文案 |
| `version` | 是 | `x.y.z` |
| `author` | 是 | |
| `homepage` | | 设置页里显示成「打开主页」按钮 |
| `license` | | 开源协议的 SPDX 标识，如 `MIT`。发布到[插件中心](plugin-center.zh-CN.md)时必填 |
| `icon`、`tint` | | Lucide 图标名或插件目录里的 `.png`；底色：`blue` `indigo` `purple` `orange` `teal` `green` `red` `gray` `graphite` |
| `permissions` | | 只能声明 `"clipboard.read"`（用 `{{clipboard}}` 时必须有）和 `"notifications"`（定时任务可以发通知）；其他权限都从清单推导 |
| `preferences` | | 见下 |
| `commands` | 是* | 至少一个（*只带 `mcpServers`、或只提供 `greetings` / `schedules` / `themes` / `switcher` 的插件可以没有） |
| `mcpServers` | | 插件带的 MCP 服务器；插件启用时它们的工具变成命令。见 [MCP 服务器](mcp-client.zh-CN.md#插件可以带服务器) |
| `greetings` | | 空搜索框里显示的文字，见[搜索框寄语](#搜索框寄语) |
| `schedules` | | 定时运行的脚本，可以发通知，见[定时任务与通知](#定时任务与通知) |
| `themes` | | 界面主题，可带背景图和生效日期，见[主题](#主题) |
| `switcher` | | App 切换条：按住修饰键弹出编号的 App，见 [App 切换条](#app-切换条) |

### 偏好设置

在「设置 › 插件」里展开插件时显示。

| 字段 | 说明 |
|---|---|
| `id` | 字母、数字、`_`、`-`；用 `{{pref.<id>}}` 引用 |
| `type` | `text`、`secret`（只存钥匙串，掩码输入）、`select`、`checkbox`（`"true"` / `"false"`） |
| `title`、`description`、`placeholder` | 文案 |
| `required` | 没填时命令不运行，提示去设置里填 |
| `default` | secret 不能有默认值；select 的默认值必须是某个选项的 value |
| `options` | 仅 select：`[{"title": …, "value": "…"}]` |
| `allowedHosts` | http 地址以 `{{pref.<id>}}` 开头时，这个地址允许指向的主机名 |

### 命令

| 字段 | 说明 |
|---|---|
| `id` | 插件内唯一；结果 id 是 `plugins:<插件 id>/<命令 id>` |
| `title`、`subtitle` | 文案。标题在任何界面语言下都能搜到，支持拼音和首字母（`ggfy` 能找到「谷歌翻译」） |
| `keywords` | 额外的搜索词。第一个会作为提示里的「关键词」 |
| `icon`、`tint` | 覆盖插件的图标 |
| `argument` | `{ "placeholder": 文案, "required": 布尔 }`。进入命令范围后，搜索框里的文字就是 `{{query}}`；`placeholder` 显示在搜索框里作提示 |
| `form` | 面板表单视图里的字段（`text`、`textarea`、`select`），每个有 `id`、`label`、`placeholder`、`required`、`default`（模板，只能用 `{{query}}`、日期和非密钥的偏好设置）、`options` |
| `action` | 回车时做什么。`action` 和 `list` 只能写一个 |
| `list` | 脚本驱动的列表，见[列表命令](#列表命令) |

带 `argument`、`form` 或 `list` 的命令接受输入。为了不让日常搜索误触发插件，全局搜索里不会把文字交给它：输入 `flomo`（或 `flomo 你好`、`gh rust`）只列出这个命令，右侧提示 <kbd>Tab</kbd>。在它上面按 <kbd>Tab</kbd>（或 <kbd>↵</kbd>）进入这个命令自己的范围：搜索栏左侧出现插件名的标签（多命令的插件写命令名），颜色同命令图标，然后：

- **表单**命令（flomo）：光标直接进表单，<kbd>↵</kbd> 提交，<kbd>⇧↵</kbd> 换行；
- **参数**命令（`gh`、`npm`）：搜索框里打的字就是 `{{query}}`，结果里显示将要打开的网址，<kbd>↵</kbd> 执行；
- **列表**命令：按搜索框里的字运行列表脚本。

按 <kbd>Esc</kbd>，或在搜索框（和表单）为空时按 <kbd>⌫</kbd>，回到全局搜索。不接受输入的命令（打开固定网址、复制一段文字）在全局搜索里照旧回车直接执行。

### 动作

| `type` | 字段 | 说明 |
|---|---|---|
| `open` | `url` | 用 macOS 的 `open` 打开链接（任意 scheme：`https:`、`obsidian:`、`things:`……） |
| `copy` | `text` | 复制到剪贴板 |
| `paste` | `text` | 复制后向前台 App 发 ⌘V（需要辅助功能权限，没有时只复制） |
| `http` | `method`（`GET` `POST` `PUT` `PATCH` `DELETE`）、`url`、`headers`、`json` 或 `body`、`timeoutMs`（≤ 30000，默认 10000）、`success`、`message`、`errorPath` | 见下 |
| `script` | `path`、`args`、`env`、`stdin`、`timeoutMs`（≤ 120000，默认 30000）、`output`（默认 `message`，可选 `silent`、`copy`、`paste`） | 运行插件目录里的脚本 |

**http。** 地址必须以 `https://` 或 `http://` 加固定的主机名开头，或者以声明了 `allowedHosts` 的 `{{pref.<id>}}` 开头。主机名部分不能是模板：启用插件之前就要能确定它会访问哪里。运行时 Helmp 还会按渲染后的地址再查一次主机名、不跟随重定向，请求头的值里有换行就拒绝。`success.status` 列出算作成功的状态码（默认任意 2xx）；`success.jsonPath` + `success.equals` 再检查响应里的某个字段（`optional: true` 表示字段存在时才检查）。`message` 是成功提示，可以用 `{{response.<路径>}}`；`errorPath` 指定失败时从 JSON 响应里取哪一段作为原因。失败一律作为错误显示，带上状态码和服务端给的原因。

**script。** `path` 相对插件目录，不能跳出插件目录（会先解析符号链接再检查）。`args` 每一项就是一个 argv 参数，由模板渲染；全程不经过 shell，所以输入里的 `; rm -rf` 只是普通文字。`env` 增加环境变量（另外总会有 `HELMP_PLUGIN_DIR`、`HELMP_PLUGIN_ID` 和 `HELMP_PLUGIN_DATA_DIR`，见[插件数据](#插件数据)）；`stdin` 写进脚本的标准输入。工作目录是插件目录。脚本可执行就直接执行，否则按 `#!` 行找解释器。非零退出码作为错误显示，附 stderr 末尾几行。

## 模板语法

标为模板的字符串里可以写 `{{ … }}`：

| 变量 | 值 |
|---|---|
| `{{query}}` | 命令范围里搜索框的文字（或深链接的 `q`） |
| `{{form.<id>}}` | 表单字段 |
| `{{pref.<id>}}` | 偏好设置（secret 只在用到时才读钥匙串） |
| `{{item.title}}` `{{item.subtitle}}` `{{item.arg}}` `{{item.uid}}` `{{item.url}}` | 选中的列表项（只在 `list.action` 里可用） |
| `{{response.<路径>}}` | JSON 响应里的字段（只在 `http.message` 里可用），如 `data.id`、`items.0.title` |
| `{{clipboard}}` | 剪贴板文字。必须声明 `"permissions": ["clipboard.read"]`；只在用到时读取；表单初值和列表脚本里不可用 |
| `{{date}}` `{{time}}` `{{date:%Y/%m/%d %H%M}}` | 本地日期 `2026-11-10`、时间 `14:05`，或任意 `strftime` 格式 |

过滤器从左到右依次应用：`|url`（百分号编码，放进网址的内容都要加）、`|json`（按 JSON 字符串转义，不带引号；只有手写文本 `body` 时才需要）、`|trim`、`|upper`、`|lower`。例如 `https://www.npmjs.com/search?q={{query|trim|url}}`。

模板不支持条件和表达式：需要逻辑就用脚本。写错的变量名、过滤器名会在校验时报错，而不是渲染成空串。

## 权限

权限从清单推导出来，在设置里显示，启用插件时需要你确认：

| 权限 | 来源 |
|---|---|
| 访问网络：`主机名` | `http` 地址的主机名，或地址所来自的偏好设置的 `allowedHosts` |
| 在浏览器中打开网页 / 打开 `obsidian://` 链接（会启动对应的 App） | `open` 地址的 scheme |
| 打开任意链接或文件 | 整段都是模板的 `open` 地址，或没写 `action` 的列表（打开 `item.arg`） |
| 读取剪贴板 | `"permissions": ["clipboard.read"]` |
| 写入剪贴板 | `copy` / `paste` 动作，`script` 的 `output` 为 `copy` / `paste` |
| 向前台应用发送 ⌘V | `paste` |
| 运行插件目录里的脚本 | `script` 动作和 `list` 命令。脚本以你的用户身份运行、不受沙盒限制：只启用你信任的插件 |
| 运行本地程序：`npx -y pkg` | `mcpServers` 里的每个 `command`，连同 `args` 和 `env` 显示完整命令行（同样以你的身份运行、不受沙盒限制）。其中任何一项或 `cwd` 变了都要重新确认 |
| 访问网络：`主机` | 也包括 `mcpServers` 里的每个 `url` |
| 在搜索框显示提示语 | `greetings` |
| 在后台定时运行插件目录里的脚本 | `schedules` |
| 发送通知 | `"permissions": ["notifications"]` |
| 提供界面主题（并在指定日期自动换上） | `themes`（带 `dates`） |
| 按住修饰键时显示 App 切换条（需要辅助功能权限） | `switcher` |

自带插件默认启用。你的插件默认停用，启用时 Helmp 记下你确认过的权限；权限变了会再问一次。

## 列表命令

列表命令在它的范围里（选中命令按 <kbd>Tab</kbd>）随你输入运行脚本，把脚本输出的条目显示成结果。输出格式就是 [Alfred 的 Script Filter JSON](https://www.alfredapp.com/help/workflows/inputs/script-filter/json/)，很多现成脚本可以直接用：

```json
{"items": [
  {"uid": "helmp", "title": "helmp", "subtitle": "~/code/helmp", "arg": "/Users/me/code/helmp",
   "icon": {"path": "icons/repo.png"}, "text": {"copy": "helmp"}},
  {"title": "没有更多结果", "valid": false}
]}
```

| 字段 | 用途 |
|---|---|
| `title` | 必填 |
| `subtitle`、`arg`、`uid`、`quicklookurl` | 显示，或作为 `{{item.subtitle}}`、`{{item.arg}}`、`{{item.uid}}`、`{{item.url}}` 使用。`arg` 可以是数组（按换行拼接） |
| `icon.path` | png / jpg（相对插件目录或绝对路径）；`"type": "fileicon"` 时用这个文件在访达里的图标 |
| `valid: false` | 只是提示行，回车什么也不做 |
| `text.copy` | ⌘K「复制」复制的内容（默认是 `arg`） |

```json
{
  "id": "recent",
  "title": { "en": "Recent Projects", "zh-Hans": "最近项目" },
  "keywords": ["proj"],
  "list": {
    "script": { "path": "bin/recent.sh", "args": ["{{query}}"], "timeoutMs": 1000 },
    "action": { "type": "open", "url": "{{item.arg}}" },
    "minQueryLength": 0,
    "cacheSeconds": 5
  }
}
```

列表脚本能用 `{{query}}` 和偏好设置（不能用表单和剪贴板），必须在 `timeoutMs`（默认 1000，最多 3000）内结束；同一输入的结果缓存 `cacheSeconds` 秒（至少 1 秒）。最多显示 200 项。脚本失败、或者输出的不是上面这种 JSON 时，列表里只显示一行错误和原因。没写 `action` 时，选中一项会把 `item.arg` 当作网址或路径打开。

## 搜索框寄语

插件可以往搜索框里放一句话：每日一句、小提示、特定日期的一句话。它作为搜索框的占位文字显示，所以只在全局搜索、输入框为空时看得到，一打字就消失。进入命令范围后显示范围自己的提示；刚启动时「正在建立应用索引…」仍然优先。

```json
{
  "schemaVersion": 1,
  "id": "com.example.daily-quote",
  "name": "Daily Quote",
  "version": "1.0.0",
  "author": "Example",
  "greetings": {
    "rotation": "daily",
    "items": [
      { "en": "Well begun is half done.", "zh-Hans": "良好的开端是成功的一半。" },
      "Done is better than perfect."
    ],
    "dates": [
      { "date": "01-01", "text": "Happy New Year!" },
      { "date": "2027-06-01", "text": "Only on June 1, 2027" }
    ]
  }
}
```

完整示例见 [`examples/plugins/com.example.daily-quote`](../examples/plugins/com.example.daily-quote/plugin.json)。插件可以只有 `greetings`、没有命令。

| 字段 | 说明 |
|---|---|
| `rotation` | `open`（默认）：每次打开面板换下一条。`daily`：每天一条，按顺序轮换，跨月、跨年接着往下 |
| `items` | 平常轮换的文案 |
| `dates` | 指定某天显示的 `{ "date", "text" }`。`MM-DD` 每年重复；`YYYY-MM-DD` 只那一天 |

规则：

- **日期优先。** 当天有匹配的 `dates` 时代替平常的轮换。同一天 `YYYY-MM-DD` 优先于 `MM-DD`；同一天有多条时按 `rotation` 轮换。每年重复的 `02-29` 在平年落到 2 月 28 日（那天没有自己的 `02-28` 时）。
- **本机时间。** 「今天」按 Mac 的时区算。
- **同时只显示一个插件的。** 多个已启用的插件都提供寄语时，今天有按日期指定文案的插件优先；否则用插件 id 排序最前的那个。想让后面的显示，在「设置 › 插件」里打开前一个插件，关掉「搜索框提示语」。
- **限制。** `items` 和 `dates` 至少一条、合计最多 1000 条；每条一行、最多 120 个字。文案是纯文本，和其他文案字段一样可以写中英文。
- **不拖慢面板。** 寄语是纯声明：不联网、不跑脚本，打开面板时只在内存里挑一条。会自己变的内容（天气、订阅）请用列表命令，或者更新插件。

寄语是一项权限（「在搜索框显示提示语」）：启用插件时要确认；插件更新后新加了寄语，也要重新确认。

## 主题

插件可以提供界面主题。用户在「设置 › 外观」里，在「跟随系统 / 浅色 / 深色」下面选主题：主题只换配色，浅 / 深仍按原来的设置，所以每个主题都要有浅色、深色两套。启动器面板、设置窗口和引导窗口都会换上。

```json
{
  "schemaVersion": 1,
  "id": "com.example.seasonal-themes",
  "name": "Seasonal Themes",
  "version": "1.0.0",
  "author": "Example",
  "themes": [
    {
      "id": "winter",
      "name": { "en": "Winter Holidays", "zh-Hans": "冬日节庆" },
      "light": { "background": "#fdf8f2", "foreground": "#2b1d17", "accent": "#b3261e", "selection": "#b3261e" },
      "dark": { "background": "#182030", "foreground": "#f3efe6", "accent": "#e0b64a", "selection": "#9a2a22" },
      "image": { "light": "images/winter-light.png", "dark": "images/winter-dark.png" },
      "dates": [{ "from": "12-20", "to": "12-26" }]
    }
  ]
}
```

带两个主题和配图的完整示例见 [`examples/plugins/com.example.seasonal-themes`](../examples/plugins/com.example.seasonal-themes/plugin.json)。插件可以只有 `themes`、没有命令，最多提供 10 个主题。

| 字段 | 说明 |
|---|---|
| `id` | 插件内唯一（字母、数字、`_`、`-`） |
| `name` | 设置里主题卡片上的名字（文案） |
| `light`、`dark` | 配色，都是 `#rrggbb`：`background`（面板和窗口的底色，半透明由 Helmp 自己加）、`foreground`（文字）、`accent`（开关、选中的标签、主按钮）、`selection`（列表选中行） |
| `image` | 可选，插件目录里的图片 `{ "light", "dark" }`（至少一张）：png、jpg、webp 或 gif，不超过 4 MiB。只铺在搜索栏后面，上面压一层底色，结果列表始终落在纯色底上 |
| `dates` | 可选，日期段 `{ "from", "to" }`，含两头（`to` 缺省等于 `from`）。都写 `MM-DD`（每年重复；`from` 比 `to` 晚表示跨年），或都写 `YYYY-MM-DD`（只那一段） |
| `hidden` | 可选，写 `true` 时不在「设置 › 外观」里列出，直到它生效那天（给惊喜用，比如生日主题）。到日子照常换上 |

只开放这四个颜色；其余颜色（次要文字、侧栏、选中行和按钮上的文字）由它们推导。校验会检查推导后的结果读不读得清，读不清时报出字段和对比度：

- `foreground` 与 `background`：至少 4.5:1；次要文字（由两者混出来）至少 3:1。
- `accent` 与 `background`：至少 3:1。
- 浅色套的底色要比文字亮，深色套要比文字暗：输入框等系统组件按浅 / 深配色。
- 有背景图时：用图的平均颜色与底色各半混合（搜索栏一带最少压着这么多底色），文字同样要满足上面的对比度。浅色套配浅色图，深色套配深色图。图很花时平均色过了也可能显得乱，记得在面板里看一眼。
- 选中行和强调色底上的文字自动取白或黑，哪个清楚用哪个。

日期：

- **到日子自动换上。** 今天落在某个日期段里时，这个主题代替用户选的主题，日期段结束的第二天交还。用户的选择本身不会被改写。「设置 › 外观」顶部会说明哪个主题生效、到哪天，并有「今天不用」按钮（点错了可以「今天也用」）；「按日期自动切换主题」开关可以整个关掉。
- **按本机时区。** 「今天」是电脑所在时区的日期。每年重复的 `02-29`（无论在开头还是结尾）在平年落到 2 月 28 日。
- **同时只有一个。** 几个主题同时在日期内时，取插件 id 排序最前的（同一插件内按清单顺序）。
- **停用或卸载插件** 后马上回到默认配色。用户的选择仍然记着，重新启用插件后恢复。

主题是一项权限（「提供界面主题」；有主题带 `dates` 时是「提供界面主题，并在指定日期自动换上」）：启用插件时要确认；插件更新后新加了主题或日期，也要重新确认。

## App 切换条

插件可以提供一个 App 切换条（类似 Manico）：**单独按住**一个修饰键（默认 ⌥）一会儿，屏幕中间弹出一排带编号的 App；按住不放再按编号（1…9、0，然后 A…Z）就切到那个 App，没运行的会打开；也可以直接点。松开修饰键收起，按 Esc 也收起。

```json
{
  "schemaVersion": 1,
  "id": "com.example.app-switcher",
  "name": "App Switcher",
  "version": "1.0.0",
  "author": "Example",
  "preferences": [
    { "id": "source", "type": "select", "title": "列哪些 App", "default": "running",
      "options": [
        { "title": "正在运行的 App", "value": "running" },
        { "title": "程序坞", "value": "dock" },
        { "title": "我固定的 App", "value": "pinned" }
      ] },
    { "id": "apps", "type": "text", "title": "固定的 App", "placeholder": "Safari, 微信, com.apple.Notes" }
  ],
  "switcher": { "modifier": "option", "source": "{{pref.source}}", "apps": "{{pref.apps}}" }
}
```

公共插件中心的 [App 切换条](https://github.com/PeterChen1997/helmp-plugins/tree/main/plugins/dev.helmp.app-switcher) 就是这样写的，修饰键也做成了偏好设置。插件可以只有 `switcher`、没有命令。需要 Helmp 0.4.37 及以上（旧版会把 `switcher` 当成不认识的字段，报错不加载）。

| 字段 | 说明 |
|---|---|
| `modifier` | 按住哪个修饰键：`option`（默认，左右都算）、`right-option`、`command`、`right-command`、`control` |
| `source` | 列哪些 App：`running`（正在运行、有程序坞图标的 App，按启动顺序，默认）、`dock`（访达和固定在程序坞里的 App，按程序坞顺序，后面接上其他正在运行的 App）、`pinned`（`apps` 里列的，按列的顺序） |
| `apps` | 固定的 App，每行或逗号分隔一个：App 名（英文名或中文名都行）、bundle id（`com.apple.Safari`）或 `.app` 路径（可以用 `~`）。`source` 可能是 `pinned` 时必填。找不到的会写在切换条底部 |
| `delayMs` | 按住多久才弹出，毫秒，100–1000，默认 300 |

`modifier`、`source`、`apps` 可以写字面值，也可以整段写成 `{{pref.<id>}}`，交给用户在「设置 › 插件」里选：`modifier` 和 `source` 要引用 select（选项只能是上表里的值），`apps` 要引用 text。

行为：

- **快速的组合键不会带出切换条。** 只有单独按住那一个修饰键才开始计时；同时按着别的修饰键（⌥⌘、⇧⌥）、计时期间按了别的键（⌥Space 唤起面板、⌥← 跳词）、点了鼠标（⌥ 拖拽），都会取消，要松开再按下才会重新计时。
- **平时不吞键。** 只在切换条显示期间拦截编号键和 Esc，其余按键照常交给前台 App。切换条不抢焦点。编号按键盘上的物理位置认（与输入法、键盘布局无关）。
- **最多 36 个**（1…9、0、A…Z），一行十个，第一行对应数字行。
- **同时只有一个。** 几个已启用的插件都提供了切换条时，取插件 id 排序最前的，其余写进日志。改偏好设置、启用或停用插件后两秒内生效。
- **需要辅助功能权限**（拦截按键要用）。启用插件时如果还没有，Helmp 会弹出一次系统的授权框；授权后自动生效，不用重启。

切换条是一项权限（「按住修饰键时显示 App 切换条……」）：启用插件时要确认。

## 定时任务与通知

插件可以按时运行自己目录里的脚本——每隔几分钟、每天固定时刻、或在某个日期——脚本还可以请 Helmp 发一条 macOS 通知。适合早上的天气提醒、某个日子的提醒、定期同步数据。

```json
{
  "schemaVersion": 1,
  "id": "com.example.weather-reminder",
  "name": "Weather Reminder",
  "version": "1.0.0",
  "author": "Example",
  "permissions": ["notifications"],
  "preferences": [
    { "id": "city", "type": "text", "title": "City", "default": "Berlin" }
  ],
  "schedules": [
    { "id": "morning", "title": "Morning forecast", "at": "08:00",
      "script": { "path": "forecast.sh", "env": { "CITY": "{{pref.city}}" } } },
    { "id": "refresh", "everyMinutes": 60, "script": { "path": "refresh.sh" } },
    { "id": "new-year", "date": "01-01", "at": "09:00", "script": { "path": "new-year.sh" } }
  ]
}
```

完整示例见 [`examples/plugins/com.example.weather-reminder`](../examples/plugins/com.example.weather-reminder/plugin.json)。只有 `schedules`、没有命令的插件也是合法的。

| 字段 | 说明 |
|---|---|
| `id` | 字母、数字、`_`、`-`；同一插件里不能重复 |
| `title` | 设置里显示的名字（缺省用 `id`） |
| `everyMinutes` | 每隔 N 分钟运行，5 到 10080（一周） |
| `at` | 每天这个本地时刻运行，24 小时制 `HH:MM` |
| `date` | 在这天运行：`MM-DD` 每年重复，`YYYY-MM-DD` 只那一天（写法同寄语）。带 `at` 就是那天那个时刻，不带就是那天 Helmp 一运行就跑 |
| `hidden` | 可选，写 `true` 时不在「设置 › 插件」里列出这个任务（给惊喜用，比如生日那天的祝福）。照常运行 |
| `script.path` | 插件目录里的脚本（和 `script` 动作一样运行：可执行或带 shebang，不经过 shell） |
| `script.args`、`script.env` | 模板，只能用 `{{pref.<id>}}`、`{{date}}`、`{{time}}`（后台运行，没有输入、表单和剪贴板） |
| `script.timeoutMs` | 默认 30000，最大 120000 |

`everyMinutes`、`at`、`date`（可带 `at`）三选一。

**什么时候运行。**

- 只在 Helmp 运行时。退出 Helmp 后没有后台服务。
- 每天 / 指定日期的任务一天只跑一次。时刻过了的时候 Helmp 没开、或电脑在睡眠，就在 Helmp 启动或电脑唤醒后补跑一次——只补当天的，前几天错过的不补。
- 按间隔的任务：距上次运行满间隔就跑。离开很久回来也只跑一次，不会把错过的每一次都补上。
- 时间和日期按本机时区。夏令时切换那天照样只跑一次：钟面跳过的时刻在跳过后马上跑，重复的那一小时不会跑两遍。每年的 `02-29` 在平年落到 2 月 28 日。
- 所有插件合计同时最多跑 2 个定时脚本，同一个任务不会叠着跑。插件的脚本在跑时，自动更新先跳过它，下次再更新。
- 每个任务的上次运行记在 Helmp 自己的数据里（`plugin-schedules.json`），不在插件数据目录，插件更新、重装都不会重置它。

**输出与通知。** stdout 什么都不打印，或打印一个 JSON 对象：

```json
{"notify": {"title": "下午有雨", "body": "记得带伞", "url": "https://example.com/forecast"}}
```

`title` 必填（最多 100 个字），`body` 可选（最多 500 个字），`url`（http 或 https）在点击通知时打开。stdout 里的其他内容都算失败，日志请写到 stderr。发通知要在清单里声明 `"permissions": ["notifications"]`。启用声明了它的插件时就向 macOS 请求授权（趁你在电脑前；没问成的，第一次发通知时再问）。因为没授权没发出去的通知，你允许之后会补发，只补当天的，不重跑脚本。被拒绝后 Helmp 不会再请求，任务结果里会写明通知被关了，以及去「系统设置 › 通知」里打开。

**停止。** 停用插件、卸载、权限待确认，或在设置里单独停用某个任务，正在跑的脚本会立即结束（连同它派生的子进程）。退出 Helmp 也一样。脚本超过 `timeoutMs` 同样被这样结束。

**设置。** 「设置 › 插件」里点开插件，可以看到每个任务的运行时间、上次运行的时间和结果，以及单独停用它的开关。

**在终端里试。**

```bash
helmp plugins schedules                                  # 已启用插件的任务：id、触发、上次运行、结果
helmp plugins schedules run com.example.weather-reminder/morning   # 立即运行一次并打印结果
helmp plugins schedules watch --for 120                  # 在前台按时运行两分钟
```

「在后台定时运行脚本」和「发送通知」都是权限：启用插件时要确认；插件更新后新加了它们，也要重新确认。

## 测试插件

```bash
# 校验：字段、模板变量、主机名、脚本路径。一次列出全部问题，有问题时退出码为 1。
helmp plugins validate path/to/plugin
# 同上，输出 JSON（ok、id、version、commands、permissions、permissions_text、errors），给脚本和 agent 读。
helmp plugins validate path/to/plugin --json

# 列出插件及状态（enabled / disabled / needs-consent / error）。
helmp plugins

# 无副作用地运行：打开、复制、粘贴、发往真实主机的请求都只打印出来。
# 全局搜索里接受输入的命令只是入口，对它回车只是进入它的范围。
HELMP_DRY_RUN=1 helmp query "npm"
HELMP_DRY_RUN=1 helmp run plugins:dev.helmp.quicklinks/npm npm        # enter scope plugins:dev.helmp.quicklinks/npm
# --scope <命令结果 id> 相当于选中这个命令按 Tab。
HELMP_DRY_RUN=1 helmp query --scope plugins:dev.helmp.quicklinks/npm react
HELMP_DRY_RUN=1 helmp run plugins:dev.helmp.quicklinks/npm react --scope plugins:dev.helmp.quicklinks/npm
HELMP_DRY_RUN=1 helmp run plugins:com.example.flomo/memo 你好 --scope plugins:com.example.flomo/memo --form content="你好 #测试"
```

全局搜索里没有这个结果、而它的 id 本身是一个命令范围时，`helmp run` 会到这个范围里找，所以 `helmp run plugins:dev.helmp.quicklinks/npm react` 也可以。

演练模式（`HELMP_DRY_RUN=1`）下 `{{clipboard}}` 变成 `[clipboard]`，不读你的剪贴板；发往真实主机的 http 请求只打印 `[dry-run] http POST <地址> <正文>`（密钥打码），不会发出去。脚本照常运行，和脚本命令一致。

自动化测试时，用隔离的数据目录运行：`HELMP_DATA_DIR=<临时目录> HELMP_DRY_RUN=1`。只有两者同时设置时：

- 密钥从 `HELMP_TEST_SECRETS='{"<插件 id>/<偏好设置 id>": "值"}'` 读取，绝不碰钥匙串。不在这种模式下时这个变量被忽略。
- 允许并真正发出发往 `127.0.0.1` / `localhost` 的请求，所以锁定在 `flomoapp.com` 的插件也能指向本机的假服务。
- `HELMP_SCHEDULE_MINUTE_MS` 把定时任务的「一分钟」调短，`HELMP_SCHEDULE_TICK_MS` 设调度器多久检查一次，这样 `helmp plugins schedules watch --for 3` 就能让一个五分钟的任务跑好几次。通知只打印成 `[dry-run] notify <标题> | <正文> | <链接>`，不真的发出。

Helmp 自己的端到端测试（[`tests/e2e_plugins.rs`](../tests/e2e_plugins.rs)）就是这样跑的。

## 发布到插件中心

[插件中心](plugin-center.zh-CN.md)里是经过审核、谁都能一键安装的插件。发布你的插件：

1. 在 `plugin.json` 里写上 `"license"`（SPDX 标识，比如 `"MIT"`），再加一个 `README.md`，说明插件做什么、有哪些命令、怎么配置。256×256 的 `icon.png` 可选。
2. 文件夹保持干净：只放 UTF-8 文本文件和 PNG 图片，不要符号链接和隐藏文件；最多 64 个文件，单个文件不超过 512 KiB，总共不超过 2 MiB。id 用你自己的域名（不要用 `dev.helmp.*`）。
3. 运行 `helmp plugins validate <文件夹>`。
4. 运行 `helmp plugins submit <文件夹>`。它按注册表 CI 的同一套规则检查，打印权限、文件清单和将要做的事，然后停下，不做任何改动。确认后运行 `helmp plugins submit <文件夹> --yes`。这一步需要已登录的 [GitHub CLI](https://cli.github.com/)（`gh auth login`）。它会用你的账号 fork [PeterChen1997/helmp-plugins](https://github.com/PeterChen1997/helmp-plugins)，推送名为 `plugin/<id>-<版本>` 的分支（文件放在 `plugins/<id>/`），然后开一个 PR。PR 描述里列出权限、每个文件的 SHA-256 和审核清单。最后打印 PR 地址。
5. 维护者审核 PR。合并后注册表会重新生成 `index.json`，插件就出现在插件中心里。

发布更新：提升 `version` 后再提交一次。装过这个插件的用户会看到「有更新」；权限有变化时，他们要重新确认。

Claude Code、Codex 这类 coding agent 可以通过 Helmp 的 MCP 服务（`helmp mcp`）替你写插件、校验并提交，但运行提交这一步之前，必须先把计划给你看，等你同意。

## 深链接

`helmp://plugin/<插件 id>/<命令 id>?q=<文字>` 调用一个命令。只打开链接（且必填内容都有）的命令直接执行；接受输入的命令打开面板并进入它的范围，`<文字>` 作为输入（flomo 表单已填好），等你回车；其余命令也只在面板里显示出来等你回车，所以网页里的链接没法替你提交任何内容。见 [deeplinks.md](deeplinks.md)。

```bash
open "helmp://plugin/dev.helmp.quicklinks/npm?q=react"
open "helmp://plugin/dev.helmp.flomo/memo?q=%23%E7%81%B5%E6%84%9F"
```
