import { Image, computed, effect, keymap, mount, platform, signal, untracked } from "nsh";
import { Application, GlobalShortcut, Menu, Tray, Window } from "nsh/desktop";
import { shortcuts } from "./shortcuts";
import traySvg from "../assets/tray.svg";
import {
  ALL_TRAY_METER_ICONS,
  buildTrayTitle,
  createTrayMeter,
  trayIconForBucket,
  type TrayIconMode,
} from "./components/trayMeter";
import * as app from "./store/app";
import { CaptionHudWindow } from "./windows/CaptionHud";
import { HistoryWindow, focusSearchInput } from "./windows/HistoryWindow";

function MainWindowBody() {
  keymap.bind(shortcuts.search.key, focusSearchInput);

  keymap.bind(shortcuts.settings.key, () => {
    app.settingsOpen.set(!app.settingsOpen());
  });

  keymap.bind("mod+1", () => {
    app.settingsOpen.set(false);
  });

  keymap.bind(
    shortcuts.play.key,
    () => {
      void app.togglePlayPause();
    },
    { when: "notEditing", overFocused: "pointer" }
  );

  keymap.bind("escape", () => {
    if (app.exportOpen()) {
      app.exportOpen.set(false);
    } else if (app.settingsOpen()) {
      app.settingsOpen.set(false);
    } else if (app.searchQuery()) {
      app.updateSearchQuery("");
    }
  });

  return <HistoryWindow />;
}

export default function App() {
  void app.initApp();
  Application.setQuitMode("explicit");

  const offReopen = Application.on("reopen", () => {
    app.mainWindowOpen.set(true);
  });

  const trayVolumeBucket = signal(0);
  const meter = createTrayMeter((bucket) => trayVolumeBucket.set(bucket));

  if (typeof Image?.prefetch === "function") {
    for (const uri of ALL_TRAY_METER_ICONS) {
      void Image.prefetch(uri).catch(() => {});
    }
  }

  const offRequest = Application.on("quitRequest", app.requestQuit);
  const offQuit = Application.on("quit", async () => {
    meter(null);
    await app.finishRecordingAndSettings();
    app.disposeAppListeners();
    GlobalShortcut.unregisterAll();
    offReopen();
    offRequest();
    offQuit();
  });

  const record = () => void (app.recState() === "idle" ? app.startRecording() : app.stopRecording());
  const pause = () => void app.togglePauseRecording();
  const bookmark = () => void app.bookmarkLatest();
  const settingsItem = {
    label: "设置...",
    shortcut: shortcuts.settings.key,
    onSelect: () => {
      app.mainWindowOpen.set(true);
      app.settingsOpen.set(true);
    },
  };
  const recordItem = (active: boolean) => ({
    label: app.saving() ? "保存中…" : active ? "停止录音" : "开始录音", disabled: app.saving(), shortcut: shortcuts.record.key, onSelect: record,
  });
  const pauseItem = (paused: boolean) => ({
    label: paused ? "继续录音" : "暂停录音", shortcut: shortcuts.pause.key, onSelect: pause,
  });
  const bookmarkItem = { label: "给当前句打书签", shortcut: shortcuts.bookmark.key, onSelect: bookmark };

  void GlobalShortcut.register(shortcuts.record.key, record);
  void GlobalShortcut.register(shortcuts.pause.key, pause);
  void GlobalShortcut.register(shortcuts.bookmark.key, bookmark);

  effect(() => {
    if (app.audioTestActive() && (!app.mainWindowOpen() || !app.settingsOpen() || app.settingsTab() !== "audio")) {
      void app.stopAudioTest();
    }
  });

  effect(() => {
    meter(app.recState() === "recording" ? app.audioLevel() : app.audioTestActive() ? app.audioTestMeter().level : null);
  });

  let lastTrayKey = "";

  effect(() => {
    const state = app.recState();
    const isActive = state === "recording" || state === "paused";
    const elapsed = isActive ? app.recElapsedText() : "";
    // AppKit reapplies the title on each Tray.set. Sample the meter with the clock
    // while the title is visible so audio-level changes don't redraw it.
    const bucket = platform.os === "macos" && isActive
      ? untracked(trayVolumeBucket)
      : trayVolumeBucket();
    const testing = app.audioTestActive();
    const hud = app.hudVisible();
    const winOpen = app.mainWindowOpen();
    const curTheme = app.theme();
    const trayMode: TrayIconMode =
      state === "recording" ? "recording" : testing ? "testing" : "idle";
    const trayKey = `${state}|${elapsed}|${bucket}|${testing}|${hud}|${winOpen}|${curTheme}`;
    if (trayKey === lastTrayKey) {
      return;
    }
    lastTrayKey = trayKey;

    const statusLabel = app.saving() ? "正在保存录音" :
      state === "recording"
        ? `正在录音 · ${elapsed}`
        : state === "paused"
          ? `录音已暂停 · ${elapsed}`
          : testing
            ? "输入音量测试中"
            : "待机中";

    Tray.set({
      icon: trayIconForBucket(bucket, traySvg, trayMode),
      tooltip: app.saving() ? "Echo 正在保存录音" :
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
        app.mainWindowOpen.set(true);
      },
      menu: [
        { label: `状态：${statusLabel}`, disabled: true },
        { type: "separator" },
        recordItem(isActive),
        isActive && pauseItem(state === "paused"),
        isActive && bookmarkItem,
        { type: "separator" },
        {
          label: hud ? "隐藏悬浮字幕" : "显示悬浮字幕",
          checked: hud,
          onSelect: () => app.hudVisible.set(!hud),
        },
        {
          label: winOpen ? "隐藏主窗口" : "显示主窗口",
          onSelect: () => app.mainWindowOpen.set(!winOpen),
        },
        {
          label: curTheme === "dark" ? "切换到浅色主题" : "切换到暗黑主题",
          onSelect: () => app.toggleTheme(),
        },
        settingsItem,
        { type: "separator" },
        {
          label: "退出 Echo",
          onSelect: app.requestQuit,
        },
      ],
    });
  });

  const hasActiveSession = computed(() => Boolean(app.activeSession()));
  effect(() => {
    const isActive = app.recState() !== "idle" && !app.saving();
    const isPaused = app.recState() === "paused";
    const hasSession = hasActiveSession();

    Menu.setApplicationMenu([
      {
        label: "Echo",
        submenu: [
          { role: "about", label: "关于 Echo" },
          { type: "separator" },
          settingsItem,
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
          recordItem(isActive),
          { ...pauseItem(isPaused), disabled: !isActive },
          { ...bookmarkItem, disabled: !hasSession },
          { type: "separator" },
          {
            label: "导出当前会话...",
            disabled: !hasSession,
            onSelect: () => void app.openExportModal("md"),
          },
        ],
      },
      {
        label: "视图",
        submenu: [
          {
            label: "搜索转写内容",
            shortcut: shortcuts.search.key,
            onSelect: () => {
              app.mainWindowOpen.set(true);
              focusSearchInput();
            },
          },
          {
            label: app.hudVisible() ? "隐藏悬浮字幕" : "显示悬浮字幕",
            onSelect: () => app.hudVisible.set(!app.hudVisible()),
          },
          {
            label: app.theme() === "dark" ? "切换到浅色主题" : "切换到暗黑主题",
            onSelect: () => app.toggleTheme(),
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
        open={app.mainWindowOpen()}
        closeOnPress={false}
        onClosePress={() => {
          if (app.keepInBackground()) {
            app.mainWindowOpen.set(false);
            app.showToast("主窗口已隐藏，后台继续运行");
          } else {
            app.requestQuit();
          }
        }}
        onOpenChange={({ open }) => app.mainWindowOpen.set(open)}
      >
        <MainWindowBody />
      </Window>

      <CaptionHudWindow />
    </>
  );
}

mount(App);
