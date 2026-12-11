# Echo 产品与技术规格说明书

> 状态：v0.4（核心决策已确认）
> 更新日期：2026-12-10
> 仓库路径：`echo`

## 1. 概述与目标

### 1.1 产品定位

Echo 是一款基于 **NSH（Native Shell）** 与 **TSX + Rust（`nshm`）** 构建的桌面端工具。它常驻系统后台，持续录制语音并显示置顶实时字幕，同时将每次会话的音频文件与带时间戳的字幕索引存入本地数据库，支持关键词检索与毫秒级回溯播放。

### 1.2 目标平台

- **首期主平台**：macOS（AppKit 原生视图渲染）与 Linux（GTK 4 原生视图渲染），覆盖双平台的系统托盘常驻、Floating HUD 窗口以及音频设备接入。
- **后续扩展**：UI 层使用 NSH 跨端 TSX 与 Tailwind 语法，音频采集与存储层通过 Rust Trait 隔离平台差异，后续扩展至 Windows（Win32/Direct2D）。

### 1.3 v1 非目标（Non-Goals）

为控制首版复杂度，以下能力明确不纳入 v1 范围：

- 云端账号系统与多端同步（所有音频与数据库均保留在本地）。
- 基于大模型的会议纪要总结、待办提取与问答功能。
- 多人声纹聚类与说话人自动识别（Diarization）。
- 移动端（iOS / Android）适配与打包。

---

## 2. 核心场景与功能需求

### 2.1 系统托盘与后台常驻（P0）

- **关闭窗口不退出**：关闭历史回溯主窗口后，应用进程继续在后台运行，系统托盘 / macOS 菜单栏保留常驻图标。
- **状态指示**：托盘图标直接反映当前状态（待机、录音中、已暂停）。
- **快捷菜单操作**：
  - 开始 / 暂停 / 停止录音。
  - 显示 / 隐藏悬浮字幕条（HUD）。
  - 为当前时刻或最近一句字幕打书签（Bookmark）。
  - 打开历史回溯主窗口。
  - 退出应用（安全刷盘并关闭录音会话）。

### 2.2 悬浮实时字幕条（Floating HUD，P0）

- **窗口层级**：通过 `nsh/desktop` 创建面板窗口，始终置顶悬浮在会议软件、视频播放器或浏览器上方。
- **双态字幕渲染（基于 `is_final` 标志）**：
  - 未结束且可能被纠正（`is_final = false`）：实时流式输出并允许 ASR 根据后续上下文原地改写（如纠偏同音字与标点），默认使用蓝色（`#60A5FA` / `#0284C7`）与左边框标记，支持在设置中自定义显示颜色。
  - 已结束定稿（`is_final = true`）：触发断句或停止录音后锁定文本、转为定稿文字颜色（默认 `#EDEDED` / `#111111`，支持在设置中自定义）并持久化写入本地 SQLite，旧字幕平滑向上滚出。
- **辅助反馈与交互**：
  - 极细实时音量波形条或电平指示，确认麦克风正常收音。
  - 支持鼠标拖拽窗口位置、调节透明度与字号（P1）。
  - 悬浮条内提供一键暂停、停止与打书签按钮。

### 2.3 历史回溯与检索工作区（P0 / P1）

- **会话列表与归档（P0）**：左侧按日期分组展示录音会话，支持重命名会话标题、查看录制时长与字幕条数。
- **全文检索（P0）**：基于 SQLite FTS5 搜索历史字幕内容，命中结果高亮展示并支持点击直达对应会话与时间点。
- **点击字幕精确回放（P0）**：
  - 展示音频时间轴与播放控件（播放 / 暂停、进度拖拽、0.75x ~ 2.0x 倍速切换）。
  - 点击任意一句字幕，立即定位到该会话对应的音频文件与毫秒偏移并开始播放。
  - 音频播放过程中，字幕流自动滚动并高亮当前正在播放的句子。
- **书签筛选与导出（P1）**：支持仅查看已加书签的重点片段；支持将单次会话导出为 Markdown（带时间戳）、SRT 字幕文件或纯文本 TXT。

### 2.4 权限与本地隐私（P0）

- 应用启动或首次开启录音时请求系统麦克风权限（macOS 需配置 `NSMicrophoneUsageDescription`，Linux 需正常访问 ALSA / PulseAudio / PipeWire 音频设备）。
- 若开启系统音频内录（P1），macOS 需引导用户授权「录屏与系统音频录音」权限，Linux 可通过 PipeWire / PulseAudio 的 Monitor 源直接捕获系统输出音频。
- 所有原始音频文件、SQLite 数据库文件与书签数据全部存储在用户本地应用数据目录，默认不上传任何音视频数据（仅在用户主动配置云端 ASR 时，音频流才发往指定接口）。

---

## 3. UI 设计规范与组件库选型

### 3.1 为什么不直接使用 Web 端组件库

NSH 并不是基于 WebView 的套壳方案，没有浏览器 DOM 环境。TSX 代码运行在内置 QuickJS 虚拟机中，通过细粒度 Signals 直接驱动各平台的原生 UI 视图（如 macOS AppKit）。因此，依赖浏览器 DOM 或 React DOM 的 Web 组件库（例如 Vercel 官方 Geist UI React、Web 版 `shadcn/ui`）无法直接在 NSH 中运行。

### 3.2 组件库选型方案

采用与 Vercel Geist 设计语言高度接近的 NSH 原生组件方案：

1. **基础组件库首选：`shadcn-nsh`（GitHub: `aningdev/shadcn-nsh`）**
   - 基于 NSH 官方无样式行为层 `nsh/base` 构建，无第三方运行时依赖，可通过 `nsh add` 引入或复制源码到项目中按需定制。
   - 内置默认 `shadcn` 主题（黑白灰高对比度、1px 细边框、克制圆角），视觉气质与 Vercel Geist 属于同一体系，且支持 `apple`、`solid-glass` 等主题切换。
2. **备选方案：`nsh-shadcn`（GitHub: `caoxing9/nsh-shadcn`）**
   - 以 Rust `nshm` 形式移植的 `shadcn/ui`（New York v4 风格），支持在 TSX 项目中直接消费组件与 Variants。
3. **样式与定制层：`nsh/base` + NSH 原生 Tailwind + `theme.json`**
   - 通用表单、按钮、列表、弹窗使用 `shadcn-nsh`；实时字幕 HUD 与音频时间轴等强定制视图直接使用 NSH Tailwind 原子类与设计 Token 编写。
   - **验证前提**：由于 `shadcn-nsh` 与 `nsh-shadcn` 均为社区生态项目，在 M0 阶段搭建骨架时必须首先核实它们与本机安装的最新版 NSH CLI 的兼容性。

### 3.3 视觉 Token 规范（Vercel Geist 风格）

界面以暗黑模式为默认基调（兼顾浅色模式适配），悬浮字幕条额外支持半透明毛玻璃背景：

| Token 角色 | 暗黑模式色值 | 说明与用途 |
|---|---|---|
| `background` | `#000000` / `#0A0A0A` | 主窗口画布底色 |
| `surface` | `#111111` | 卡片、侧边栏与播放器容器背景 |
| `border` | `#262626` | 1px 分割线与控件描边 |
| `foreground` | `#EDEDED` | 主文本与已结束定稿（`is_final = true`）字幕默认色（可在设置中覆盖） |
| `muted` | `#888888` | 次要信息、待机提示文字与时间戳 |
| `pending` | `#60A5FA`（暗黑）/ `#0284C7`（浅色） | 未结束且可能被纠正的实时字幕（`is_final = false`）默认色（可在设置中覆盖） |
| `recording` | `#E5484D` | 录音中状态指示灯与停止按钮强调色 |
| `bookmark` | `#F5A623` | 书签高亮标记与时间轴标注点 |
| `font-mono` | 系统等宽字体 | 专门用于毫秒时间戳、时长与快捷键提示 |

### 3.4 三界面布局规划

1. **托盘菜单（Tray Menu）**：紧凑列表结构，顶部显示当前录音状态与计时，中部为录音控制与 HUD 开关，底部为「打开历史回溯」和「退出」。
2. **悬浮字幕条（Floating HUD）**：无系统标题栏的横向浮窗（默认宽 640px、高 108px，可缩放）。顶部显示录音状态、电平和控件。正文连续排版，按窗口宽度折行。字幕填满时，上半部分向上滚出，为新字幕留出空间。
3. **历史回溯主窗口（History Workspace）**：左右双栏布局。左侧固定宽度（260px）为搜索框与日期会话列表；右侧上方为会话标题、导出操作与波形播放器，下方为可滚动的带时间戳字幕流水线。

---

## 4. 系统架构（NSH Mixed：TSX + Rust `nshm`）

### 4.1 分层职责

Echo 采用 NSH 官方支持的 **Mixed 混合架构**，将视图交互与系统级 I/O 明确拆离：

- **TSX 表现层（`src/`）**：运行于 QuickJS，负责托盘、悬浮字幕 HUD 与历史主窗口的视图渲染，维护细粒度 Signals 状态，响应用户操作与快捷指令。
- **Rust 原生扩展层（`ext/echo-native/`）**：作为 `nshm` crate 编译进原生二进制，使用 `cpal` 负责音频设备采集与输出播放，使用 `symphonia` 负责音频解封装、解码与毫秒级定位，同时承担重采样、单文件音频编码落盘、VAD 断句、ASR 推理或网络流式转写以及 SQLite 持久化。

### 4.2 运行时数据流

```mermaid
flowchart LR
    Cap["cpal 音频采集 (Mic / Monitor)"] --> Split["PCM 分路器"]
    Split -->|"原始帧"| Enc["音频编码与单文件写入"]
    Enc --> Disk["本地会话音频 (.flac / .ogg)"]
    Split -->|"16kHz 单声道"| VAD["VAD 语音活动检测"]
    VAD --> ASR["AsrEngine (Local / Cloud)"]
    ASR -->|"Interim 事件"| HUD["TSX Signals (悬浮字幕 HUD)"]
    ASR -->|"Final 文本与时间戳"| DB[("SQLite + FTS5")]
    ASR -->|"Final 事件"| HUD
    History["历史回溯主窗口"] -->|"查询与全文检索"| DB
    History -->|"点击字幕 seek (start_ms)"| Player["symphonia 解码 + cpal 播放"]
    Disk --> Player
```

### 4.3 TSX 与 Rust 桥接契约

Rust 侧通过 NSH 宏向 TSX 暴露类型安全的命令与事件订阅接口：

**命令接口（TSX 调用 Rust，异步返回 Result）：**

- `start_session(config: SessionConfig) -> SessionId`：初始化会话、创建会话音频文件并在 `sessions` 表记录路径，同时启动录音与 ASR 管线。
- `pause_session(session_id: string)` / `resume_session(session_id: string)`：暂停或恢复采集。
- `stop_session(session_id: string)`：停止采集，刷出尾帧、封口音频文件头（header / SeekTable）并更新会话结束时间、文件大小与总时长。
- `toggle_bookmark(segment_id: number) -> boolean`：切换指定字幕句的书签状态。
- `bookmark_latest(session_id: string) -> number | null`：快捷键或 HUD 触发，为当前最新定稿句打书签。
- `list_sessions(filter: SessionFilter) -> SessionSummary[]`：分页获取历史会话列表。
- `search_segments(query: string, session_id?: string) -> SearchHit[]`：执行 FTS5 检索并返回命中句及上下文。
- `get_session_segments(session_id: string) -> Segment[]`：加载某次会话的完整字幕流。
- `play_segment(session_id: string, start_ms: number)` / `pause_playback()` / `set_playback_rate(rate: number)`：控制历史原声回放与倍速。
- `export_session(session_id: string, format: "md" | "srt" | "txt", target_path: string)`：导出字幕文件。

**事件流（Rust 主动推送至 TSX Signals）：**

- `on_audio_level`：`{ level: number }`（约 20Hz 更新，驱动 HUD 电平波形）。
- `on_transcript_interim`：`{ utterance_id: string, session_id: string, text: string, start_ms: number, end_ms: number, is_final: false }`（按 `utterance_id` 原地覆写并纠正尚未结束的识别文字，使用提示色展示，不落库或仅更新草稿）。
- `on_transcript_final`：`{ utterance_id: string, segment: Segment }`（`segment.is_final = true`，已落库锁定并转为标准文字颜色）。
- `on_session_state`：`{ session_id: string, state: "recording" | "paused" | "stopped" | "error", message?: string }`。
- `on_playback_progress`：`{ session_id: string, current_ms: number, is_playing: boolean }`（驱动波形进度条与字幕高亮跟随）。

---

## 5. 音频采集、写入与 ASR 管线

### 5.1 音频采集（`cpal`）

- **P0 麦克风输入**：使用 Rust `cpal` 采集默认或用户指定的麦克风设备音频流（macOS 走 CoreAudio，Linux 走 ALSA / PulseAudio / PipeWire）。
- **P1 系统音频内录**：Linux 下直接利用 `cpal` 枚举并采集 PipeWire / PulseAudio 的 Monitor 输入源；macOS 13+ 后续通过原生 ScreenCaptureKit 捕获系统播放音频，无需用户额外安装虚拟声卡，支持与麦克风混音或独立音轨标记。
- **重采样**：采集到的高采样率硬件流通过重采样器分出一路由 **16kHz、单声道、16-bit PCM** 格式送入 VAD 与 ASR 引擎。

### 5.2 单会话音频写入与 `symphonia` 回放

- **格式与 `symphonia` 兼容性说明**：`symphonia` 原生包含纯 Rust 实现的 **FLAC（`.flac`）**、**Ogg Vorbis（`.ogg`）** 与 WAV 解码器和精确 seek 支持，但默认不包含纯 Rust Opus 解码器（解码 Opus 需额外依赖 `symphonia-adapter-libopus` 与 C 库 `libopus`）。因此首版推荐使用 **16kHz 单声道 FLAC（`.flac`，如 `flacenc`）或 Ogg Vorbis（`.ogg`）**作为纯 Rust 默认格式，1 小时录音约 25 MB 至 40 MB，且支持 `symphonia` 无依赖毫秒级 seek。若后续确需 Opus 压缩率，再按需接入 `symphonia-adapter-libopus`。
- **单会话单文件写入与回放**：每次录音会话对应一个独立音频文件（如 `audio/<session_id>.flac` 或 `.ogg`）。录音期间流式编码写入并在停止时封口回写文件头与 SeekTable；回放时由 `symphonia` 直接对该文件执行毫秒级 seek 并解码为 PCM，再交由 `cpal` 音频输出流播放。
- **断电与崩溃恢复**：会话启动时在 `sessions` 表写入 `status = 'recording'`，录音过程中定期 flush 文件流并更新 `sessions.duration_ms`。若应用异常退出导致文件未正常封口，下次启动时自动扫描 `status = 'recording'` 的会话，对未封口音频文件执行帧扫描并补写文件头，更新真实时长与状态为 `'recovered'`，确保历史录音可正常 seek 回放。

### 5.3 ASR 引擎抽象

在 Rust 层定义统一的 `AsrEngine` Trait，隔离不同语音识别实现：

```rust
pub trait AsrEngine: Send + Sync {
    fn start(&mut self, sample_rate: u32) -> anyhow::Result<()>;
    fn push_pcm(&mut self, pcm_16k_mono: &[f32]) -> anyhow::Result<()>;
    fn finish(&mut self) -> anyhow::Result<()>;
}
```

引擎实现分为两类路线，首版实现其中一种即可跑通链路：

1. **本地离线流式 / 准流式**：
   - `sherpa-onnx`（搭配 SenseVoice 或 Paraformer 流式模型）：支持中英混说，延迟低，无网络依赖和 API 费用，首次运行需加载本地模型文件。
   - `whisper-rs` + Silero VAD：借助 VAD 切分语音段后批量识别，准确率高但整句输出延迟通常在 1 至 3 秒。
2. **云端流式 WebSocket**：
   - 接入阿里云百炼 / FunASR、火山引擎或 Deepgram 流式接口，本地极轻量、低功耗，原生态支持 Interim 与 Final 双态返回。

**断句与纠偏规则（`is_final` 状态机）**：ASR 识别同一句语音的过程中会持续输出 `is_final = false` 的流式结果，并在获得更多声学或语义上下文后原地纠正同音字与断句标点，UI 以提示色（`pending`）高亮显示该句尚未锁定。当 VAD 检测到静音边界、ASR 返回定稿信号或用户停止录音时，状态转为 `is_final = true`，写入 SQLite 并切换为标准主文本色。

---

## 6. 数据存储设计（SQLite + 本地会话音频文件）

### 6.1 选型依据：SQLite（WAL + FTS5）而非 DuckDB

- **高频小事务写入**：实时字幕每隔几百毫秒就会产生一次 `INSERT`，SQLite 开启 **WAL（Write-Ahead Logging）** 模式后并发读写极稳、二进制体积小且与 Rust（`rusqlite`）集成成熟。DuckDB 面向列式离线分析（OLAP），二进制体积大，不适合作为桌面客户端的高频行级写入引擎。
- **原生全文检索**：SQLite 内置 **FTS5** 扩展，无需额外依赖即可对数万条字幕建立倒排索引。
- **保留分析扩展性**：由于 DuckDB 原生支持直接挂载读取 `.sqlite` 文件，若后续需要增加统计分析看板，无需迁移数据即可直接分析现有库文件。
- **音频不入库**：音频字节不以大 `BLOB` 形式存入数据库，防止数据库文件迅速膨胀至数百 MB 并拖慢检索与定位性能。

### 6.2 本地目录布局

数据统一存放在各平台标准应用数据目录（macOS 下为 `~/Library/Application Support/Echo/`，Linux 下遵循 XDG 规范存放于 `~/.local/share/echo/`）：

```text
<app_data_dir>/
├── echo.db                     # SQLite 主数据库
├── echo.db-wal / echo.db-shm   # WAL 日志文件
├── config.json                 # 用户偏好与 ASR 配置
├── models/                     # 可选：本地离线 ASR 模型权重
└── audio/
    ├── <session_id_1>.flac     # 单次会话完整音频（或兼容 .ogg）
    └── <session_id_2>.flac
```

### 6.3 核心表结构（DDL）

```sql
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

-- 录音会话表
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,                      -- UUID 或 ULID
    title TEXT NOT NULL,                      -- 默认按时间戳生成，支持用户重命名
    source_type TEXT NOT NULL,                -- 'mic' | 'system' | 'mixed'
    status TEXT NOT NULL,                     -- 'recording' | 'paused' | 'completed' | 'recovered'
    asr_provider TEXT NOT NULL,               -- 使用的 ASR 引擎标识
    audio_path TEXT NOT NULL,                 -- 相对 <app_data_dir> 的音频文件路径
    audio_byte_size INTEGER NOT NULL DEFAULT 0, -- 音频文件字节大小
    started_at INTEGER NOT NULL,              -- Unix 毫秒时间戳
    ended_at INTEGER,                         -- 结束时间，进行中为 NULL
    duration_ms INTEGER NOT NULL DEFAULT 0    -- 累计有效音频时长
);

-- 字幕片段表
CREATE TABLE IF NOT EXISTS segments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    start_ms INTEGER NOT NULL,                -- 相对会话起始的毫秒偏移
    end_ms INTEGER NOT NULL,
    text TEXT NOT NULL,
    speaker TEXT,                             -- 音源标记：'mic' | 'system'，预留字段
    is_final INTEGER NOT NULL DEFAULT 1,      -- 0: 未结束可能继续纠正，1: 已结束定稿
    is_bookmarked INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_segments_session_time
    ON segments(session_id, start_ms);

-- FTS5 全文检索表（使用 trigram 分词器支持中文与英文子串匹配）
CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
    text,
    content='segments',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
    INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text);
END;

CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
    INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text);
END;

CREATE TRIGGER IF NOT EXISTS segments_au AFTER UPDATE OF text ON segments BEGIN
    INSERT INTO segments_fts(segments_fts, rowid, text) VALUES('delete', old.id, old.text);
    INSERT INTO segments_fts(rowid, text) VALUES (new.id, new.text);
END;
```

### 6.4 毫秒级定位回放流程

用户点击任意字幕 `segment` 时，回放模块按以下流程定位并起播：

1. 根据 `segment.session_id` 从 `sessions` 表读取对应的 `audio_path`。
2. 使用 `symphonia` 打开该会话音频文件（`.flac` / `.ogg`），直接 seek 到 `segment.start_ms` 处解码为 PCM，送入 `cpal` 输出流播放。
3. 播放过程中通过 `on_playback_progress` 持续将当前全局毫秒位置 `current_ms` 推送至前端，驱动波形进度条与当前字幕高亮跟随。

---

## 7. 项目目录规划与 `nsh.json` 能力声明

### 7.1 计划目录结构

```text
echo/
├── docs/
│   └── SPEC.md                 # 本文档
├── nsh.json                    # NSH 应用配置、窗口权限与原生模块声明
├── theme.json                  # Vercel Geist 风格设计 Token 定义
├── src/
│   ├── App.tsx                 # 应用入口：系统托盘、多窗口生命周期调度
│   ├── store/
│   │   ├── session.ts          # 录音状态、实时音量与字幕 Signals
│   │   └── playback.ts         # 历史回放进度与倍速 Signals
│   ├── windows/
│   │   ├── CaptionHud.tsx      # 置顶悬浮实时字幕条
│   │   └── HistoryWindow.tsx   # 历史检索、波形回放主窗口
│   └── components/             # shadcn-nsh 组件与自定义波形/字幕行组件
└── ext/
    └── echo-native/            # Rust nshm 原生扩展 crate
        ├── Cargo.toml
        └── src/
            ├── lib.rs          # NSH 桥接导出函数与事件发射
            ├── audio/          # cpal 音频采集、重采样与单文件编码落盘
            ├── asr/            # AsrEngine trait 与具体引擎实现
            ├── db/             # rusqlite 连接池、Schema 迁移与 FTS5 查询
            └── player/         # symphonia 解码、毫秒级 seek 与 cpal 播放输出
```

### 7.2 `nsh.json` 关键配置片段

悬浮字幕条需要显式声明面板窗口类型与 `floating` 层级权限，macOS 打包时需声明麦克风权限描述：

```json
{
  "name": "Echo",
  "identifier": "dev.echo.app",
  "entry": "src/App.tsx",
  "capabilities": {
    "windows": {
      "kinds": ["normal", "panel", "popup"],
      "levels": ["floating", "aboveDock"]
    }
  },
  "macos": {
    "plist": {
      "NSMicrophoneUsageDescription": "Echo 需要访问麦克风以录制音频并生成实时字幕。",
      "LSUIElement": false
    }
  }
}
```

---

## 8. 研发里程碑（M0 - M4）

| 里程碑 | 核心目标 | 验收标准 |
|---|---|---|
| **M0：工程骨架与 UI 验证** | 安装 NSH CLI，初始化 Mixed 模板，验证 `shadcn-nsh` / `nsh-shadcn` 兼容性；搭出 macOS（AppKit）与 Linux（GTK 4）双平台托盘图标、Floating HUD 与空主窗口 | 双平台下三界面可独立显示与联动，关闭主窗口后托盘驻留后台，HUD 可正常置顶悬浮 |
| **M1：音频采集与本地存储** | 实现 Rust `cpal` 麦克风采集、单会话 FLAC/Ogg 音频文件写入与异常封口恢复、SQLite WAL 建表以及 `symphonia` + `cpal` 基础回放 | 正常录音结束后生成完整音频文件，异常退出重启后可扫描修复并恢复播放，使用 `symphonia` 精准 seek 回放 |
| **M2：实时 ASR 与悬浮字幕** | 接入首个 `AsrEngine` 实现（优先本地 `sherpa-onnx` 或配置化云端流式），打通 VAD 断句与 `Interim` / `Final` 事件推送 | 说话后 HUD 实时刷新字幕并跟随电平波动，定稿句自动写入 `segments` 与 `segments_fts` |
| **M3：历史回溯与全文检索** | 完成历史工作区：会话侧边栏、FTS5 全文检索、点击字幕毫秒定位回放、书签筛选与导出 | 输入关键词秒级定位命中句，点击字幕直接从对应原声位置起播，支持导出 MD/SRT/TXT |
| **M4：系统音频与多端打包分发** | 接入 Linux PipeWire/PulseAudio Monitor 与 macOS ScreenCaptureKit 系统内录，完善 ASR 设置面板及 macOS / Linux 安装包分发 | 看视频或在线会议时可同时记录系统声音与麦克风，打包为 macOS `.app` 与 Linux 可执行包运行 |

---

## 9. 已确认决策（Confirmed Decisions）

以下 5 项关键决策已在当前版本中确认并落地到上述架构设计：

| 编号 | 决策项 | 状态 | 最终方案 |
|---|---|---|---|
| **D1** | **首期目标平台** | 已确认 | 首期完整支持 **macOS（AppKit）与 Linux（GTK 4）**，Windows（Win32/Direct2D）在后续版本扩展 |
| **D2** | **音频采集与解码栈** | 已确认 | 统一采用 Rust **`cpal`**（采集与输出播放）+ **`symphonia`**（解封装、解码与精确 seek）；默认优先使用 `symphonia` 原生纯 Rust 支持的格式（FLAC / Ogg Vorbis） |
| **D3** | **ASR 引擎路线** | 已确认 | 保留 **`AsrEngine` Trait 抽象**，支持本地离线（优先 `sherpa-onnx`）与云端流式 WebSocket 按配置切换 |
| **D4** | **应用最终命名** | 已确认 | 统一命名为 **Echo**（仓库名 `echo`，Identifier `dev.echo.app`） |
| **D5** | **音频存储粒度** | 已确认 | 采用**单会话单文件**模式（方案 A）：一次录音写入一个本地音频文件，SQLite 仅保存 `sessions.audio_path` 与 `segments` 毫秒偏移索引，不拆 `audio_chunks` 表 |
