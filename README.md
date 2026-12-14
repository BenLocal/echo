# Echo

桌面端实时语音转写与音频回放工作台，基于 NSH（Native Shell v0.9.0）与 Rust 原生模块构建，支持 macOS 与 Linux。

## 功能概览

- **悬浮实时字幕条（Caption HUD）**：支持始终置顶、跨工作区显示、实时音频电平表、S/M/L 字号切换、透明/实色背景切换，以及已确定/待确定字幕分色预览与自定义配色。
- **单场单文件录音与崩溃恢复**　应用将音频转换为 16 kHz 单声道。FLAC 录制时分块编码，保留原始 `.pcm.part` 以便恢复。WAV 直接写入 `.wav.part`，停止时补写文件头。下次启动也能恢复旧版的临时录音。支持回放 Ogg Vorbis，选择 OGG 录音时沿用 FLAC 编码。
- **实时转写引擎**　本地支持 SenseVoice Small 和 Paraformer Streaming，缺少模型时回退到语音活动检测。云端支持 FunASR、Deepgram Nova-2 和可选的讯飞 IST V2。
- **波形回放与精确跳转**　新录音内嵌 136 栏波形，旧录音按需解码。支持拖动波形、点击字幕时间戳、快进或快退 5 秒和倍速播放。
- **全文检索与书签整理**　支持按标题或转写内容检索、按句打书签、只看书签、重命名与关键词高亮。SQLite 结合 FTS5 和原文匹配处理长短关键词，支持单字和句尾检索。
- **多格式导出与系统托盘**：支持导出 Markdown、SRT 字幕、纯文本并复制到剪贴板或保存到本地；支持暗黑/浅色主题、系统菜单栏托盘常驻与全局快捷键。

转写短时跟不上录音时，应用会先缓冲待识别的音频。积压超过内存限额后，会使用系统临时目录，排空或退出时释放。磁盘空间不足时，应用会提示转写异常并尽量继续保存录音。

## 技术架构

```text
echo/
├── nsh.json                    # 应用清单、macOS 权限描述与原生依赖配置
├── theme.json                  # 暗黑/浅色语义主题变量
├── Makefile                    # 限并发构建、测试与打包入口（默认 JOBS=2）
├── assets/                     # 应用图标与 monochrome 托盘 SVG
├── docs/
│   ├── SPEC.md                 # 产品与技术规格说明
│   └── ui-prototype.html       # 界面设计原型
├── src/                        # TSX 界面层（NSH QuickJS + 原生渲染）
│   ├── App.tsx                 # 主窗口、悬浮窗、托盘、应用菜单与全局快捷键
│   ├── App.test.tsx            # 无头 UI 与原生集成测试
│   ├── store/                  # 响应式状态、主题配色与 Native 事件订阅
│   ├── windows/                # 历史回放工作台、设置页、悬浮字幕窗
│   └── components/             # 波形 Canvas、导出弹窗、图标与通知提示
└── ext/echo-native/            # Rust 原生模块（nshm）
    └── src/
        ├── db/                 # SQLite WAL + FTS5 trigram 存储层
        ├── audio/              # cpal 采集、重采样、FLAC/WAV 写入与崩溃恢复
        ├── asr/                # VAD 分段、本地模型、FunASR/Deepgram WS
        ├── player/             # symphonia 波形计算、解码与精确跳转回放
        ├── export/             # MD / SRT / TXT 导出格式化
        ├── config.rs           # 数据目录解析与 config.json 原子读写
        └── lib.rs              # NSH Native 桥接接口与单元测试
```

## 环境要求

- NSH CLI `v0.9.0+`（命令为 `nsh`，默认安装在 `~/.local/bin/nsh`）
- Rust 工具链（支持 `edition = 2024` 的 `rustc` / `cargo`）
- macOS 需授予麦克风权限（`NSMicrophoneUsageDescription` 已写入 `nsh.json`）；Linux 建议具备 PipeWire / ALSA 音频环境。

## 本地转写模型

在「设置 → 转写 → 本地离线」中，点击 SenseVoice Small 或 Paraformer Streaming 旁的「下载」。进度条显示整个模型的下载百分比，文件通过校验后显示「已安装」。下载失败时可点击「重试」。下载不会改变当前选择，也不会切换正在录音的引擎。

权重和词表来自 Hugging Face，SenseVoice 另从 GitHub 下载 Silero VAD。文件保存在应用数据目录的 `models` 下。选中的模型尚未安装时，录音只检测语音活动，不生成转写文字。

## 麦克风降噪

在「设置 → 音频 → 麦克风降噪」可以开启 GTCRN。录音期间切换会更新当前会话的音频处理。[本地模型及其校验方法](assets/gtcrn/README.md)随应用源码提供，麦克风先降噪再混音，录音和转写均使用处理后的音频。

「设置 → 音频 → 自动增益」默认开启。AGC2 提升较轻的麦克风人声，混音前分别平衡麦克风和系统播放的电平。两路音量可在录音中独立调到 0%–200%。100% 保持自动处理后的音量，0% 静音。调整仅影响后续录音和转写，不会修改电脑外放音量或已有录音。麦克风输入测试显示原始采集电平。

混音限幅始终开启，预留 2 毫秒观察下一段音频的峰值。调低系统录音音量不会削弱回声消除的播放参考信号。

「设置 → 音频 → 回声消除」默认使用自动模式，选择「系统 + 麦克风」时启用 WebRTC AEC3。Echo 先用系统播放流去除麦克风中的外放成分，再把系统流混入录音。手动切换回声消除会在下次录音生效。

macOS 14.6 及以上优先回环录制默认输出设备，首次使用时需要授权录制系统音频。开发时使用 `make dev-app` 启动带权限声明的应用。如果原生回环不可用，Echo 会尝试 BlackHole、Loopback 等虚拟输入。使用虚拟输入时需把系统播放同时路由到扬声器和虚拟设备。

## 云端转写插件

在 `crates/<插件名>/src/echo_asr_plugin.rs` 提供 `pub fn init() -> anyhow::Result<()>`，并在其中调用静态 `CloudAsrProvider` 实例的 `init()`。重新构建后，Echo 会在启动时调用发现的插件入口。

插件用 `settings_fields()` 声明字段的键、标签、提示、是否必填和输入类型。设置页根据这些元数据生成输入框，支持文本、密码、网址和数字。转写和测试连接时，插件的 `configure()` 会收到以字段键索引的配置。

本机有 `crates/iflytek` 工程时，Echo 会提供「讯飞转写」。在「设置 → 转写」切到云端模式，填写 IST V2 服务的 WebSocket 地址、API Key 和 API Secret，再点「测试连接」。地址只填写协议、主机和端口时，Echo 会补上 `/turing/v2/ist`。

## 开发、测试与打包

仓库根目录提供 `Makefile`，默认限制 Rust 编译并发（`JOBS=2`，即 `CARGO_BUILD_JOBS=2` 与 `RAYON_NUM_THREADS=2`），避免本地编译占满机器资源。如需调整并发数，可在命令中传入 `JOBS=4`。

```bash
# 查看可用目标
make help

# 开发运行（启动桌面窗口，TSX 修改支持热重载）
make dev

# macOS 热重载开发模式（以 EchoDev.app 身份运行，支持直接弹出系统麦克风权限）
make dev-app

# 静态类型检查与 Rust 模块检查
make check

# 运行常规原生测试与使用临时数据目录的无头桌面测试
make test
# 使用发布模式重跑同一套测试
make test-release

# 只运行 Rust 测试，或通过 NSH 运行包括桌面用例的套件
make test-rust
make test-ui

# 构建产物并打包到 package/<平台>/
make build
make package-macos      # 输出到 package/macos/Echo.app
make package-linux      # 输出到 package/linux/
make package-windows    # 输出到 package/windows/

# 清理生成产物
make clean
```

[性能与回归验证](docs/verification.md) 记录了测试条件、已知代价、历史修复对应的属性测试，以及各项证明的适用范围。运行 `make bench` 可以测量当前版本，`make bench BASE=241fc96 RUNS=3` 会交替测量基线和当前版本。用 `make bench-queue` 单测识别积压，指定本地模型目录后用 `make bench-model` 对照 SenseVoice 事件和耗时。`make prove` 和 `make prove-rust` 分别检查约束模型和原生帧运算。

## 快捷键

| 操作 | 快捷键 | 作用域 |
|---|---|---|
| 开始 / 停止录音 | `⌘⇧R`（Linux 为 `Ctrl+Shift+R`） | 全局 |
| 暂停 / 继续录音 | `⌘⇧P`（Linux 为 `Ctrl+Shift+P`） | 全局 |
| 当前句打书签 | `⌘⇧B`（Linux 为 `Ctrl+Shift+B`） | 全局 |
| 搜索会话与字幕 | `⌘K` | 应用内 |
| 播放 / 暂停音频 | `Space` | 应用内（非输入框焦点时） |
| 打开设置 | `⌘,` | 应用内 |

## 本地数据存储

所有录音文件、SQLite 数据库（`echo.db`）、配置文件（`config.json`）与离线模型目录默认存放在系统应用数据目录下（macOS 为 `~/Library/Application Support/dev.echo.app`，Linux 为 `~/.local/share/dev.echo.app`）。

转写设置在 `config.json` 中以密文保存。备份或迁移配置时，需要同时保留同目录的 `asr-config.key`。

开发或测试时可设置环境变量 `ECHO_DATA_DIR` 覆盖数据存储路径，避免污染日常使用数据；`make test-ui` 会自动使用临时目录并在测试结束后清理。

## 许可证

详见 [LICENSE](LICENSE)。
