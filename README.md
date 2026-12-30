# 速记日记（diary-quick）

独立 Rust 小窗，把一句话直接追加进 Obsidian 当天日记，不依赖 DSH、Python 或 Obsidian 运行。与 DSH `/d` 使用同一套文件格式和锁协议，可并存。

详细安装、设置、快捷键、配置与排障说明见 [使用手册](docs/使用手册.md)。

## 界面预览

<img src="docs/images/input.png" width="420" alt="输入窗"> <img src="docs/images/input-undo.png" width="420" alt="写完一条后再次呼出：撤回上一条">

<img src="docs/images/settings.png" width="440" alt="设置窗口"> <img src="docs/images/settings-more.png" width="440" alt="设置窗口下半部分：日记目录 / 其他">

（macOS 版截图；Windows 版界面相同，仅默认键位为 Ctrl/Alt。）

## 下载安装

从 [GitHub Releases](https://github.com/falian123/diary-quick-app/releases) 下载最新安装包。

### Windows（x64）

- 安装版：`diary-quick-<版本>-windows-x64-setup.exe`，双击安装。无需管理员权限，默认装到 `%LOCALAPPDATA%\Programs\diary-quick`，可选择创建桌面快捷方式。安装包未做代码签名，若 SmartScreen 提示，点「更多信息 → 仍要运行」。
- 便携版：`diary-quick-<版本>-windows-x64-portable.zip`，解压到可写目录后运行其中的 `diary-quick.exe`。

### macOS（Apple Silicon / Intel 通用）

- 下载 `diary-quick-<版本>-macos-universal.zip`（或 `.dmg`），解压/打开后把 `diary-quick.app` 拖入「应用程序」。
- 应用为 ad-hoc 签名、未经过 Apple 公证。首次打开请右键点击应用选「打开」；若仍被拦截，可在终端执行 `xattr -dr com.apple.quarantine /Applications/diary-quick.app` 后再打开。
- 使用双击 `Ctrl` 呼出前，需要在 系统设置 → 隐私与安全性 → 辅助功能 中勾选 `diary-quick.app`（详见下方 macOS 说明）。

### 首次配置

- Windows：右键托盘图标 →「设置…」，在「日记目录」中填入 Obsidian Daily 目录并保存；也可以把 `diary-config.example.json` 复制为 `diary-config.json` 后填写 `diary_dir`，或设置环境变量 `DIARY_DIR`。
- macOS：配置文件位于 `~/Library/Application Support/diary-quick/diary-config.json`，打开设置窗口填写日记目录即可。
- 设置窗口默认热键：Windows 为 `Ctrl+Alt+S`，macOS 为 `Super+Alt+S`。

## 使用

1. 首次使用先配置日记目录：右键托盘图标 →「设置…」中填写；也可在可执行文件同目录放 `diary-config.json` 填 `diary_dir`，或设环境变量 `DIARY_DIR`（优先级最高）。Windows 安装版的配置文件在安装目录 `diary-config.json`，macOS 在 `~/Library/Application Support/diary-quick/diary-config.json`；仓库里的 `diary-config.example.json` 是空白模板。
2. 运行程序：默认隐蔽在后台，不进任务栏/Dock；系统托盘出现一个渐变图标（Windows 11 可能在右下角 `∧` 隐藏区，可拖出来常显）。
3. 连按两下 `Ctrl` 呼出（每次轻点按住不超过 0.35 秒、期间没按其它键，两次轻点间隔不超过 0.45 秒；旧配置里的 `Ctrl+Alt+D`/`Super+Alt+D` 会自动迁移）：单层圆角浅色输入卡，左上角应用图标，宽度随文字变宽、到上限后自动增高；顶部窄条可拖动窗口，右上角图钉图标提示窗口是否总在最前（蓝色=已置顶，灰色=未置顶），点击图钉即可切换；Windows 底部有一行提示当前快捷键，macOS 不显示这条底栏（错误与撤回按钮临时显示在顶部窄条中段）。
4. 输入内容，`Enter` 写入；成功后按偏好收起，失败时输入框描边变红并保留原文。用中文输入法组字时按 `Enter` 只确认候选词、不会误提交（上屏后 0.15 秒内的回车也被忽略）。
5. 刚写完一条后重新呼出，Windows 底部（macOS 顶部窄条）会出现「撤回上一条」按钮：点击会校验并删掉刚追加的那段内容，把原文放回输入框供修改后重新提交（整份校验失败时不会删除任何内容，输入框有草稿时会先提示清空）。
6. 呼出键按“隐藏 / 显示”切换：窗口已在前台时按呼出键才隐藏；窗口被其他窗口盖住或失去焦点时，按呼出键会把它重新拉到前台并聚焦。若在设置中把呼出键录成 `Super + \``（Win + ·），注意 Windows Terminal 的 Quake/下拉终端默认也占用这个键，冲突时启动会自动打开设置窗口提示注册失败。

## 快捷键（默认值，均可在设置窗口里改）

| 作用 | 默认 | 生效范围 |
| --- | --- | --- |
| 显示 / 隐藏速记窗 | 双击 `Ctrl` | 全局（Windows/macOS 通用；macOS 需辅助功能授权） |
| 打开设置窗口 | `Ctrl+Alt+S`（macOS `Super+Alt+S`） | 全局 |
| 切换窗口总在最前 | `Ctrl+Alt+T` | 全局（macOS 默认 `Super+Alt+T`） |
| 提交（按“提交后自动收起”偏好） | `Enter` | 窗口内 |
| 提交但不收起 | `Ctrl+Enter` | 窗口内 |
| 换行 | `Shift+Enter` | 窗口内 |
| 清空草稿 | `Ctrl+Shift+Backspace` | 窗口内 |
| 隐藏窗口（保留草稿） | `Esc` | 窗口内 |

## 设置窗口

右键托盘图标 →「设置…」，或按全局键 `Ctrl+Alt+S`。窗口分五区：全局快捷键、窗口内快捷键、偏好、日记目录、其他。

- 每行右侧是圆角开关（蓝色=启用）：关闭 = 停用该快捷键（保存为空字符串）；重新打开恢复默认键。
- 点击开关左侧的键帽胶囊进入录制：直接按下新的组合键即保存，按 `Esc` 取消录制。全局键至少含 `Ctrl`/`Alt`/`Super` 之一，且不能与另一个全局键重复（"双击 Ctrl"是独立项，不参与重复判断）；窗口内键不能只是普通字符键；与同类其他键重复会被拒绝。全局键注册失败（被占用，或 macOS 未授予辅助功能权限）时保留原值并给出红字提示。
- 录制全局键期间会先临时注销全部全局键，避免新按键被系统吞掉；结束或取消后自动重新注册。设置页重新勾选启用某个全局键若被占用，则停用该键并红字提示。
- 偏好区三个开关：提交后自动收起窗口、窗口总在最前、显示托盘图标（此项与旧版一致，重启后生效）。
- 日记目录：输入绝对路径，失焦或按 `Enter` 时校验目录存在并保存到 `diary-config.json`，下次写日记即用新目录，无需重启。若设置了环境变量 `DIARY_DIR` 则以其为准。
- 恢复默认设置：「其他」区点击「恢复默认设置」→「确认恢复」后，快捷键与三项偏好全部恢复默认并立即重新注册热键、应用置顶状态；日记目录保持不动，避免误清空后无法写入。托盘的「显示托盘图标」改动仍需重启后生效，界面会提示。
- 所有改动即时保存。设置窗口 `Esc` 关闭并回到输入窗；右上角 `×` 相同。
- 托盘左键单击 = 呼出 / 隐藏；右键菜单 = 「呼出 / 隐藏」「设置…」「退出」。

## 配置项（diary-config.json）

| 字段 | 默认 | 说明 |
| --- | --- | --- |
| `diary_dir` | 空 | Obsidian Daily 目录；`DIARY_DIR` 环境变量优先 |
| `global_hotkey` | `DoubleCtrl`（双击 Ctrl） | 全局呼出/隐藏键；也可填 `Ctrl+Alt+字母` 等组合键 |
| `settings_hotkey` | `Ctrl+Alt+S` | 全局打开设置键 |
| `topmost_hotkey` | `Ctrl+Alt+T`（macOS `Super+Alt+T`） | 全局切换窗口总在最前（旧配置里的 `toggle_topmost_key` 会自动迁移） |
| `submit_key` | `Enter` | 提交（按收起偏好） |
| `submit_keep_open_key` | `Ctrl+Enter` | 提交但不收起 |
| `newline_key` | `Shift+Enter` | 换行 |
| `clear_draft_key` | `Ctrl+Shift+Backspace` | 清空草稿 |
| `hide_key` | `Esc` | 隐藏但保留草稿 |
| `always_on_top` | `false` | 窗口是否置顶（设置窗口可改） |
| `hide_on_submit` | `true` | 写入成功后自动隐藏 |
| `tray_icon` | `true` | 显示托盘图标（改动重启后生效） |

按键写法为 `Ctrl+Alt+字母` 形式（显示时会在符号两侧加空格）。窗口位置分别记在 `diary-state.json` 的 `pos`（速记窗）与 `settings_pos`（设置窗），下次回到原处；窗口尺寸自适应，无需配置。旧配置里多余的 `window_width`、`window_height` 会被忽略，可删。

## 构建

Windows（需 Rust 与 MSVC C++ 构建工具）：

```powershell
cargo build --release
```

产物 `target/release/diary-quick.exe`，连同 `diary-config.json` 放同目录。

macOS（M1，需 Rust 与 Xcode Command Line Tools）：

```bash
./build_mac.sh
```

产物 `dist/mac/diary-quick.app`（`LSUIElement=true`，不占 Dock，脚本内做 ad-hoc 签名）；必须在 macOS 上原生构建（Windows 不能交叉编译到 macOS）。Mac 上配置与状态写在 `~/Library/Application Support/diary-quick/`（`diary-config.json`、`diary-state.json`），不写进 app 包内部；`DIARY_DIR` 环境变量仍然优先。Mac 上默认呼出键同样是双击 `Ctrl`，打开设置 / 切换置顶默认为 `Super+Alt+S` / `Super+Alt+T`（`Super`=Command），都可在设置窗口内自定义。**首次使用双击 Ctrl 需授权**：系统设置 → 隐私与安全性 → 辅助功能 中勾选 `diary-quick.app`，然后重新打开程序；未授权时设置页会红字提示，仍可用组合键或托盘菜单。

构建通用版（Apple Silicon + Intel）：`./build_mac.sh --universal`，产物同为 `dist/mac/diary-quick.app`。GitHub Actions 会在推送 `v*` 标签时自动构建 Windows 安装包/便携包、macOS 通用 zip/dmg 并发布到 Releases。

> macOS 构建使用 `third_party/winit`（winit 0.30.13 的本地补丁副本，通过 `[patch.crates-io]` 接入）：修复中文输入法直接上字的全角标点（`。`、`，`、`！` 等）被当成半角字符的问题。

自行打 Windows 安装包需安装 [Inno Setup 6](https://jrsoftware.org/isinfo.php)，然后执行：

```powershell
iscc /DAppVersion=0.1.1 packaging\windows\diary-quick.iss
```

## 行为与边界

- 条目格式 `- HH:MM:SS 正文`，原文不改动（不修剪空格、不改标点、不自动加标签）；多行续行用 TAB 缩进；条目间空行分隔；换行风格跟随已有文件，新建统一 LF。
- 独占锁 `.YYYY-MM-DD.md.lock` 防止并发写，120 秒后自动清理残留锁；写后逐字节回读校验。
- 只允许单实例运行：重复启动会直接退出（Windows 命名互斥量，macOS/Linux 配置文件旁文件锁）。单实例与双击 Ctrl 回调都按“失败不崩溃”处理，锁/钩子失败时照常启动并给出设置页提示。
- 隐藏时窗口移到屏幕外并跳过整帧绘制；后台为阻塞等待的热键监听、双击 Ctrl 键盘钩子与按需写盘线程。
- 点窗口关闭按钮 = 隐藏到后台；退出走托盘右键菜单「退出」（`tray_icon=false` 时用任务管理器结束进程）。
- 呼出键：`gui_visible` 且窗口拥有焦点时才隐藏；否则显示并聚焦。Windows 显示时会尝试 `SetForegroundWindow` 解除前台锁。启动时呼出热键注册失败（如被 Windows Terminal 的 `Win + \`` 占用）会自动弹出设置窗口并用红字说明原因。
- 图标：两段式渐变书签（左条靛蓝→紫，右条青→蓝），窗口与托盘共用。Windows 的 exe 资源图标由 `build.rs` 把 `assets/icon.ico` 嵌入（用 `tools/make_icon.py` 重新生成）；macOS 的 `AppIcon.icns` 由 `build_mac.sh` 放进 `Contents/Resources`。Windows 构建需带 rc.exe 的 Windows SDK（随 MSVC C++ 构建工具安装）。
