<p align="center"><img src="assets/icon.png" width="96" alt="Terminal icon"></p>
<h1 align="center">Terminal</h1>

基于 [CPUI](https://github.com/DEEIX-AI/cpui)（纯 CPU 渲染的原生 Rust 桌面 UI）实现的项目终端，
交互模型参照 pi-web-ui 的终端面板：左侧命令栏 + 多标签终端。

| 浅色 | 深色 |
|---|---|
| ![浅色](docs/screenshot-light.png) | ![深色](docs/screenshot-dark.png) |

## 功能

- **真终端**：`portable-pty` 打开伪终端并启动 `$SHELL`，`vt100` 解析 ANSI 输出，
  支持颜色、光标、备用屏幕、1 万行滚动回溯、鼠标滚轮翻页、拖选复制；
  单击屏幕上的 `http(s)` 链接（跨软换行也能拼回整条）会用默认浏览器打开，
  比如 `gh auth login` 打印的设备登录链接。
- **多标签**：每个标签一个独立 shell / 命令，可重启、重命名、关闭；同名同目录的命令会复用并重启原标签。
- **项目**：通过系统目录选择器添加项目，记住上次打开的项目；切换终端时，侧栏自动跟随该终端所在的项目与命令。
  项目行悬浮时显示 +，一键在该项目新建终端并切换过去。
- **项目命令**：每个项目可保存自己的命令（名称 / 命令 / 工作目录），也可直接运行自动检测出的命令。
- **自动检测**（与 pi-web-ui 的服务端检测一致，并略有扩展）：
  - `package.json` 的 `scripts`，按 `bun.lock` / `pnpm-lock.yaml` / `yarn.lock` /
    `package-lock.json` / `packageManager` 选择 `bun` / `pnpm` / `yarn` / `npm`；
  - `Makefile` 目标、`justfile` 配方；
  - `pyproject.toml` 的 `project.scripts`、`tool.poetry.scripts`、`tool.uv.scripts`、
    `tool.pdm.scripts`、`tool.poe.tasks`，有 `uv.lock` 时用 `uv run`，以及 `pytest`；
  - `Cargo.toml`（`cargo run/build/test/check/clippy/fmt`）；
  - `go.mod`（`go run/build/test`）；
  - Docker Compose（`docker compose up/down/logs`）。
- **AI CLI**：扫描本机常见的 AI 命令行工具（Claude Code、Codex、Gemini CLI、OpenCode、
  Cursor Agent、Aider、Agy、Qwen Code、Amp、Copilot、Crush、Goose、Droid、OpenHands、
  Ollama、llm、ShellGPT、aichat、mods），显示版本号；装了的可一键在项目目录启动，没装的置灰。
  每个 CLI 还可以用齿轮按钮自定义参数（如 `--model opus`），参数随配置保存并在运行时拼接。
  扫描用的是交互式登录 shell 的 `PATH`（Windows 用系统 PATH），所以写在 `.zshrc` / profile 里、
  由 fnm / nvm / Homebrew 设置的目录也能找到。
- 项目与命令保存为 JSON，跨启动保留。
- **多语言**：界面文字（包括框架自带的对话框）支持简体中文与 English，在「视图 → 语言」切换，
  选择随配置保存；没选过时跟随系统语言（认不出的语言回落英文）。新增一种语言只要在
  `assets/locales/` 加一份 Fluent 文件并在 `src/i18n.rs` 的 `LANGUAGES` 里登记。

## 下载与安装

安装包按平台命名（`<版本>` 是 tag 去掉 `v`）：

| 平台 | 文件 | 使用方式 |
|---|---|---|
| macOS（仅 Apple Silicon） | `Terminal-<版本>-macos-arm64.zip` | 解压得到 `Terminal.app`，拖进「应用程序」后打开 |
| Windows 10+ x64 | `Terminal-<版本>-windows-x64.zip` | 解压后运行 `terminal.exe` |
| Linux x64（glibc 2.28+） | `Terminal-<版本>-linux-x64.tar.gz` | `tar -xzf …` 后运行 `terminal` |

macOS 包没有 Apple Developer ID 公证，首次打开可能被 Gatekeeper 拦下：右键 `Terminal.app` → 打开，
或执行 `xattr -dr com.apple.quarantine Terminal.app`。

macOS 包在本机用 `scripts/package_macos.sh` 打包（GitHub 的 macOS runner 经常不可用）：脚本构建
`Terminal.app`、生成图标、ad-hoc 签名并压缩；加 `--upload` 会直接传到 `v<版本>` 的 Release。
Windows / Linux 包由 GitHub Actions 在推送 tag 时自动构建发布。

## 运行

```bash
cargo run --release
```

需要 Rust 1.89+。CPUI 支持 macOS 13+、Windows 10+、Linux（glibc 2.28+）；macOS 只打包 Apple Silicon。

代码本身按跨平台写的：PTY 用 portable-pty（Windows 走 ConPTY），终端解析用纯 Rust 的 vt100，
路径全部是 `PathBuf`。平台差异集中在几处：登录 shell 的 PATH 只在 Unix 上获取（Windows 用进程
继承的系统/用户 PATH），可执行文件检查在 Unix 看执行位、在 Windows 找 `.exe/.cmd/.bat`，
Windows 下探测版本通过 `cmd /C` 以便运行 npm 的 `.cmd` shim，复制快捷键在 Apple 平台是 `⌘C`、
其余是 `Ctrl+Shift+C`。

## 快捷键

| 快捷键 | 作用 |
|---|---|
| `⌘T` | 新建终端 |
| `⌘W` | 关闭当前终端 |
| `⌘⇧]` / `⌘⇧[` | 下一个 / 上一个标签 |
| `⌘⇧R` | 重启当前终端 |
| `⌘K` | 清屏 |
| `⌘B` | 显示 / 隐藏命令栏 |
| `⌘C` / `⌘V` | 复制选中内容 / 粘贴（终端内） |

终端内的按键按 PTY 规则编码：Tab、Esc、方向键、Home/End、PageUp/PageDown、F1–F12、
`Ctrl+字母` 控制字符、`Option` 作为 Meta（ESC 前缀）；`Ctrl+C` 是中断，`⌘C` 才是复制。

## 项目与命令的存储位置

- macOS：`~/Library/Application Support/terminal/projects.json`
- Windows：`%APPDATA%\terminal\projects.json`
- Linux：`~/.config/terminal/projects.json`（或 `$XDG_CONFIG_HOME/terminal`）

旧版（应用曾用名 `cpterm`）的配置会在首次启动时自动读取一次，下次保存写入新路径。

## 体积与内存

macOS arm64 release 构建的实测值：

| 指标 | 数值 |
|---|---|
| 可执行文件 | 6.4 MB（无内置字体，只嵌了图标） |
| macOS 安装包 | `Terminal.app` 压缩后 2.6 MB |
| 空闲内存（一个终端标签，1200×760 窗口） | 约 90 MB RSS（多次实测 88–96 MB） |

内存主要花在 CPUI 的窗口缓冲（Retina 2× 像素）、字体与字形缓存，以及每个终端标签的
vt100 回滚缓冲（1 万行）。CPUI 自身的基准是 800×600 空闲窗口约 28 MB；更大的窗口、
打开的终端和字体缓存自然更高。

## 代码结构

| 文件 | 职责 |
|---|---|
| `src/main.rs` | 入口、快捷键绑定 |
| `src/app.rs` | 应用状态：项目侧栏、命令栏、标签、对话框、持久化 |
| `src/termview.rs` | 终端标签：PTY 会话 + 视口（回溯、选区、光标）绘制与输入 |
| `src/session.rs` | 一个 PTY 会话：子进程、写入端、vt100 解析器、读取线程 |
| `src/keys.rs` | 把 CPUI 按键编码成终端字节 |
| `src/palette.rs` | ANSI 16 色 / xterm 256 色与深浅色主题 |
| `src/detect.rs` | 从项目文件检测可运行命令 |
| `src/project.rs` | 项目 / 命令数据模型与 JSON 持久化 |
| `src/i18n.rs` | 语言表与 Fluent 翻译的安装（文字在各语言的 `.ftl` 里） |
| `assets/locales/*.ftl` | 界面文字：`en-US.ftl`（源语言）、`zh-CN.ftl` |
| `scripts/make_icon.py` | 生成 `assets/icon.png` 与 `assets/icon.ico` |
| `scripts/package_macos.sh` | 打包、签名并压缩 macOS 的 `Terminal.app` |

## 测试

```bash
cargo test
```

覆盖命令检测、按键编码、真实 PTY 会话，以及无窗口的整帧渲染与“输入打到 shell”的端到端测试；
翻译文件之间缺消息、变量不一致，或界面没有按选定语言绘制，测试都会失败。

文档截图由一个默认跳过的测试生成：`cargo test screenshot -- --ignored`（图片写到临时目录）。

## 已知限制

- 不实现鼠标上报（`vim` 等 TUI 里用键盘即可），不支持终端图片协议与分屏。
- 自动检测以选中的项目目录为准（未选项目时取标签的启动目录）；切换/添加项目时自动刷新，也可点命令栏上方的刷新按钮重扫。
