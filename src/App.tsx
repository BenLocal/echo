import { Image, computed, effect, keymap, mount, platform, signal, untracked } from "nsh";
import { Application, GlobalShortcut, Menu, Tray, Window } from "nsh/desktop";
import traySvg from "../assets/tray.svg";
import {
  ALL_TRAY_METER_ICONS,
  buildTrayTitle,
  quantizeVolumeWithHysteresis,
  smoothVolume,
  trayIconForBucket,
  type TrayIconMode,
} from "./components/trayMeter";
import {
  activeSession,
  audioLevel,
  audioTestActive,
  audioTestLevel,
  bookmarkLatest,
  disposeAppListeners,
  exportOpen,
  hudVisible,
  initApp,
  keepInBackground,
  mainWindowOpen,
  recElapsedText,
  recState,
  searchQuery,
  settingsOpen,
  showToast,
  startRecording,
  stopRecording,
  theme,
  togglePauseRecording,
  togglePlayPause,
  toggleTheme,
  openExportModal,
} from "./store/app";
import { CaptionHudWindow } from "./windows/CaptionHud";
import { HistoryWindow, focusSearchInput } from "./windows/HistoryWindow";

function MainWindowBody() {
  keymap.bind("mod+k", () => {
    focusSearchInput();
  });

  keymap.bind("mod+,", () => {
    settingsOpen.set(!settingsOpen());
  });

  keymap.bind("mod+1", () => {
    settingsOpen.set(false);
  });

  keymap.bind(
    "space",
    () => {
      void togglePlayPause();
    },
    { when: "notEditing", overFocused: "pointer" }
  );

  keymap.bind("escape", () => {
    if (exportOpen()) {
      exportOpen.set(false);
    } else if (settingsOpen()) {
      settingsOpen.set(false);
    } else if (searchQuery()) {
      searchQuery.set("");
    }
  });

  return <HistoryWindow />;
}

export default function App() {
  void initApp();
  Application.setQuitMode("explicit");

  const offReopen = Application.on("reopen", () => {
    mainWindowOpen.set(true);
  });

  let smoothedLevel = 0;
  let lastBucketAt = 0;
  let pendingBucket: number | null = null;
  let bucketTimer: ReturnType<typeof setTimeout> | undefined;
  const MIN_TRAY_ICON_INTERVAL_MS = 160;

  if (typeof Image?.prefetch === "function") {
    for (const uri of ALL_TRAY_METER_ICONS) {
      void Image.prefetch(uri).catch(() => {});
    }
  }

  const offQuit = Application.on("quit", async () => {
    clearTimeout(bucketTimer);
    bucketTimer = undefined;
    if (recState() !== "idle") {
      await stopRecording();
    }
    disposeAppListeners();
    GlobalShortcut.unregisterAll();
    offReopen();
    offQuit();
  });

  void GlobalShortcut.register("mod+shift+r", () => {
    if (recState() === "idle") {
      void startRecording(false);
    } else {
      void stopRecording();
    }
  });

  void GlobalShortcut.register("mod+shift+p", () => {
    if (recState() !== "idle") {
      void togglePauseRecording();
    }
  });

  void GlobalShortcut.register("mod+shift+b", () => {
    void bookmarkLatest();
  });

  const trayVolumeBucket = signal(0);

  effect(() => {
    const isRecording = recState() === "recording";
    const testing = audioTestActive();
    const active = isRecording || testing;
    const rawLevel = isRecording ? audioLevel() : testing ? audioTestLevel() : 0;

    if (!active) {
      clearTimeout(bucketTimer);
      bucketTimer = undefined;
      pendingBucket = null;
      smoothedLevel = 0;
      if (trayVolumeBucket() !== 0) {
        trayVolumeBucket.set(0);
      }
      return;
    }

    smoothedLevel = smoothVolume(smoothedLevel, rawLevel);
    const nextBucket = quantizeVolumeWithHysteresis(smoothedLevel, trayVolumeBucket());
    if (nextBucket === trayVolumeBucket() && pendingBucket === null) {
      return;
    }

    const now = Date.now();
    const waitMs = MIN_TRAY_ICON_INTERVAL_MS - (now - lastBucketAt);
    if (waitMs <= 0) {
      clearTimeout(bucketTimer);
      bucketTimer = undefined;
      pendingBucket = null;
      lastBucketAt = now;
      trayVolumeBucket.set(nextBucket);
    } else {
      pendingBucket = nextBucket;
      if (!bucketTimer) {
        bucketTimer = setTimeout(() => {
          bucketTimer = undefined;
          const b = pendingBucket;
          pendingBucket = null;
          if (b !== null) {
            lastBucketAt = Date.now();
            trayVolumeBucket.set(b);
          }
        }, waitMs);
      }
    }
  });

  let lastTrayKey = "";

  effect(() => {
    const state = recState();
    const isActive = state !== "idle";
    const elapsed = isActive ? recElapsedText() : "";
    // AppKit reapplies the title on each Tray.set. Sample the meter with the clock
    // while the title is visible so audio-level changes don't redraw it.
    const bucket = platform.os === "macos" && isActive
      ? untracked(trayVolumeBucket)
      : trayVolumeBucket();
    const testing = audioTestActive();
    const hud = hudVisible();
    const winOpen = mainWindowOpen();
    const curTheme = theme();
    const trayMode: TrayIconMode =
      state === "recording" ? "recording" : testing ? "testing" : "idle";
    const trayKey = `${state}|${elapsed}|${bucket}|${testing}|${hud}|${winOpen}|${curTheme}`;
    if (trayKey === lastTrayKey) {
      return;
    }
    lastTrayKey = trayKey;

    const statusLabel =
      state === "recording"
        ? `正在录音 · ${elapsed}`
        : state === "paused"
          ? `录音已暂停 · ${elapsed}`
          : testing
            ? "输入音量测试中"
            : "待机中";

    Tray.set({
      icon: trayIconForBucket(bucket, traySvg, trayMode),
      tooltip:
        state === "recording"
          ? `Echo — 录音中 ${elapsed}`
          : state === "paused"
            ? `Echo — 已暂停 ${elapsed}`
            : testing
              ? "Echo — 输入音量测试中"
              : "Echo — 语音实时转写",
      title: buildTrayTitle({
        recState: state,
        elapsedText: elapsed,
      }),
      onClick: () => {
        mainWindowOpen.set(true);
      },
      menu: [
        { label: `状态：${statusLabel}`, disabled: true },
        { type: "separator" },
        {
          label: isActive ? "停止录音" : "开始录音",
          shortcut: "mod+shift+r",
          onSelect: () => {
            if (isActive) {
              void stopRecording();
            } else {
              void startRecording(false);
            }
          },
        },
        isActive && {
          label: state === "paused" ? "继续录音" : "暂停录音",
          shortcut: "mod+shift+p",
          onSelect: () => void togglePauseRecording(),
        },
        isActive && {
          label: "给当前句打书签",
          shortcut: "mod+shift+b",
          onSelect: () => void bookmarkLatest(),
        },
        { type: "separator" },
        {
          label: hud ? "隐藏悬浮字幕" : "显示悬浮字幕",
          checked: hud,
          onSelect: () => hudVisible.set(!hud),
        },
        {
          label: winOpen ? "隐藏主窗口" : "显示主窗口",
          onSelect: () => mainWindowOpen.set(!winOpen),
        },
        {
          label: curTheme === "dark" ? "切换到浅色主题" : "切换到暗黑主题",
          onSelect: () => toggleTheme(),
        },
        {
          label: "设置...",
          shortcut: "mod+,",
          onSelect: () => {
            mainWindowOpen.set(true);
            settingsOpen.set(true);
          },
        },
        { type: "separator" },
        {
          label: "退出 Echo",
          onSelect: () => Application.quit(),
        },
      ],
    });
  });

  const hasActiveSession = computed(() => Boolean(activeSession()));
  effect(() => {
    const isActive = recState() !== "idle";
    const isPaused = recState() === "paused";
    const hasSession = hasActiveSession();

    Menu.setApplicationMenu([
      {
        label: "Echo",
        submenu: [
          { role: "about", label: "关于 Echo" },
          { type: "separator" },
          {
            label: "设置...",
            shortcut: "mod+,",
            onSelect: () => {
              mainWindowOpen.set(true);
              settingsOpen.set(true);
            },
          },
          { type: "separator" },
          { role: "hide", label: "隐藏 Echo" },
          { role: "hideOthers" },
          { role: "showAll" },
          { type: "separator" },
          { role: "quit", label: "退出 Echo" },
        ],
      },
      {
        label: "编辑",
        submenu: [
          { role: "undo" },
          { role: "redo" },
          { type: "separator" },
          { role: "cut" },
          { role: "copy" },
          { role: "paste" },
          { role: "selectAll" },
        ],
      },
      {
        label: "录音",
        submenu: [
          {
            label: isActive ? "停止录音" : "开始录音",
            shortcut: "mod+shift+r",
            onSelect: () => void (isActive ? stopRecording() : startRecording(false)),
          },
          {
            label: isPaused ? "继续录音" : "暂停录音",
            shortcut: "mod+shift+p",
            disabled: !isActive,
            onSelect: () => void togglePauseRecording(),
          },
          {
            label: "给当前句打书签",
            shortcut: "mod+shift+b",
            disabled: !hasSession,
            onSelect: () => void bookmarkLatest(),
          },
          { type: "separator" },
          {
            label: "导出当前会话...",
            disabled: !hasSession,
            onSelect: () => void openExportModal("md"),
          },
        ],
      },
      {
        label: "视图",
        submenu: [
          {
            label: "搜索转写内容",
            shortcut: "mod+k",
            onSelect: () => {
              mainWindowOpen.set(true);
              focusSearchInput();
            },
          },
          {
            label: hudVisible() ? "隐藏悬浮字幕" : "显示悬浮字幕",
            onSelect: () => hudVisible.set(!hudVisible()),
          },
          {
            label: theme() === "dark" ? "切换到浅色主题" : "切换到暗黑主题",
            onSelect: () => toggleTheme(),
          },
        ],
      },
      {
        label: "窗口",
        submenu: [{ role: "minimize" }, { role: "zoom" }, { role: "close" }],
      },
    ]);
  });

  return (
    <>
      <Window
        id="main"
        title="Echo"
        defaultSize={{ width: 1120, height: 740 }}
        minSize={{ width: 780, height: 520 }}
        titleBar={{ style: "hidden", height: 42 }}
        restoreBounds
        open={mainWindowOpen()}
        closeOnPress={false}
        onClosePress={() => {
          if (keepInBackground()) {
            mainWindowOpen.set(false);
            showToast("主窗口已隐藏，后台继续运行");
          } else {
            Application.quit();
          }
        }}
        onOpenChange={({ open }) => mainWindowOpen.set(open)}
      >
        <MainWindowBody />
      </Window>

      <CaptionHudWindow />
    </>
  );
}

mount(App);
