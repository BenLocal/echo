import { computed, effect, keymap, mount } from "nsh";
import { Application, GlobalShortcut, Menu, Tray, Window } from "nsh/desktop";
import traySvg from "../assets/tray.svg";
import { buildTrayTitle, quantizeVolume, trayIconForBucket } from "./components/trayMeter";
import {
  activeSession,
  audioLevel,
  audioTestActive,
  audioTestLevel,
  bookmarkLatest,
  disposeAppListeners,
  exportOpen,
  formatTime,
  hudVisible,
  initApp,
  keepInBackground,
  mainWindowOpen,
  recElapsedMs,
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

  const offQuit = Application.on("quit", async () => {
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

  const trayVolumeBucket = computed(() => {
    const lv =
      recState() === "recording"
        ? audioLevel()
        : audioTestActive()
          ? audioTestLevel()
          : 0;
    return quantizeVolume(lv);
  });

  effect(() => {
    const state = recState();
    const isActive = state !== "idle";
    const elapsed = formatTime(recElapsedMs(), false);
    const bucket = trayVolumeBucket();
    const testing = audioTestActive();
    const statusLabel =
      state === "recording"
        ? `正在录音 · ${elapsed}`
        : state === "paused"
          ? `录音已暂停 · ${elapsed}`
          : testing
            ? "输入音量测试中"
            : "待机中";

    Tray.set({
      icon: trayIconForBucket(bucket, traySvg),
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
        audioTestActive: testing,
        bucket,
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
          label: hudVisible() ? "隐藏悬浮字幕" : "显示悬浮字幕",
          checked: hudVisible(),
          onSelect: () => hudVisible.set(!hudVisible()),
        },
        {
          label: mainWindowOpen() ? "隐藏主窗口" : "显示主窗口",
          onSelect: () => mainWindowOpen.set(!mainWindowOpen()),
        },
        {
          label: theme() === "dark" ? "切换到浅色主题" : "切换到暗黑主题",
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

  effect(() => {
    const isActive = recState() !== "idle";
    const isPaused = recState() === "paused";
    const hasSession = Boolean(activeSession());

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
