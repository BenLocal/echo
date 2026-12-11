import { EchoNative } from "echo-native";
import { describe, expect, open, test } from "nsh/test";
import {
  quantizeVolume,
  quantizeVolumeWithHysteresis,
  smoothVolume,
  trayIconForBucket,
} from "./components/trayMeter";

async function waitForSegments(sessionId: string, minCount: number, timeoutMs = 12_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const segs = await EchoNative.getSessionSegments(sessionId);
    if (segs.length >= minCount) return segs;
    await new Promise((r) => setTimeout(r, 150));
  }
  return EchoNative.getSessionSegments(sessionId);
}

describe("Echo desktop application", () => {
  test("fills the main window at its default size", async () => {
    const app = await open("./App.tsx", { platform: "linux" });
    await app.waitFor("id:history-window-root");

    const contentSize = app.window("main").state()!.contentBounds.size;
    const layout = app.layout("id:history-window-root")!;
    expect(Math.abs(layout.width - contentSize.width)).toBeLessThanOrEqual(1);
    expect(Math.abs(layout.height - contentSize.height)).toBeLessThanOrEqual(1);
  });

  test("shows clean empty workspace without demo audio buttons and navigates settings", async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1120,
      height: 740,
    });

    await app.waitFor("id:history-window-root");
    await app.waitFor("id:empty-workspace");
    await app.waitFor("id:empty-record-btn");
    expect(app.shows("id:load-demo-btn")).toBe(false);

    // Settings 4 tabs & theme switch
    await app.press("id:open-settings-btn");
    await app.waitFor("id:settings-view");

    await app.press("id:theme-light-btn");
    await app.press("id:theme-dark-btn");

    await app.press("id:settings-tab-audio");
    await app.waitUntil(() => app.texts().some((t) => t.includes("音频配置")));
    await app.waitFor("id:audio-test-card");
    await app.waitFor("id:audio-test-btn");
    expect((await EchoNative.getConfig()).echoCancellation ?? null).toBeNull();
    await app.press("id:echo-cancellation-off");
    expect((await EchoNative.getConfig()).echoCancellation).toBe(false);
    await app.press("id:echo-cancellation-auto");
    expect((await EchoNative.getConfig()).echoCancellation ?? null).toBeNull();
    await app.press("id:mic-noise-on");
    expect((await EchoNative.getConfig()).micNoiseSuppression).toBe(true);
    await app.press("id:mic-noise-off");
    expect((await EchoNative.getConfig()).micNoiseSuppression).toBe(false);

    await app.press("id:settings-tab-asr");
    await app.waitUntil(() => app.texts().some((t) => t.includes("语音转写设置")));

    await app.press("id:settings-tab-storage");
    await app.waitUntil(() => app.texts().some((t) => t.includes("存储与快捷键")));
    expect(app.shows("id:settings-load-demo-btn")).toBe(false);

    await app.press("id:settings-back-btn");
    await app.waitUntil(() => !app.shows("id:settings-view"));
  });

  test("searches recorded sessions, toggles playback mute, deletes segments, and exports", async () => {
    await EchoNative.init();
    const config = await EchoNative.getConfig();
    const created = await EchoNative.startSession({
      title: "集成测试会话",
      sourceType: "mic",
      codec: "FLAC 16kHz",
      asrMode: "local",
      localModel: "sensevoice",
      simulateInput: true,
    });
    const engine = await EchoNative.getRecordingAsrEngine(created.id);
    expect(engine).toBeTruthy();
    await EchoNative.saveConfig({ ...config, micNoiseSuppression: true });
    const enabled = await waitForSegments(created.id, 1);
    expect(enabled.length).toBeGreaterThanOrEqual(1);
    await EchoNative.saveConfig({ ...config, micNoiseSuppression: false });
    expect(await EchoNative.getRecordingAsrEngine(created.id)).toBe(engine);
    const disabled = await waitForSegments(created.id, enabled.length + 1);
    expect(disabled.length).toBeGreaterThan(enabled.length);
    await EchoNative.stopSession(created.id);
    const finalSegs = await EchoNative.getSessionSegments(created.id);

    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1120,
      height: 740,
    });

    await app.waitFor("id:history-window-root");
    await app.waitFor("id:playback-clock");
    await app.waitUntil(() => !app.texts().includes("0 个会话"));

    // Search via FTS / substring and clear
    await app.type("id:search-input", "cpal");
    await app.waitUntil(() => app.texts().some((t) => t.includes("命中")));
    await app.press("id:search-clear-btn");
    await app.waitUntil(() => !app.texts().some((t) => t.includes("命中")));

    // Toggle bookmark filter
    await app.press("id:filter-bookmark-btn");
    await app.press("id:filter-bookmark-btn");

    // Toggle playback mute & restore 100% volume
    await app.waitFor("id:playback-mute-btn");
    await app.waitUntil(() => app.texts().includes("100%"));
    await app.press("id:playback-mute-btn");
    await app.waitUntil(() => app.texts().includes("0%"));
    await app.press("id:playback-mute-btn");
    await app.waitUntil(() => app.texts().includes("100%"));

    // Delete an individual segment and verify count drops by 1
    const beforeCount = finalSegs.length;
    await app.waitUntil(() => app.texts().includes(`${beforeCount} 句`));
    await app.press("label:删除录音片段 >> nth=0");
    await app.waitUntil(() => app.texts().includes(`${beforeCount - 1} 句`));

    // Export modal MD / SRT / TXT + clipboard copy
    await app.press("id:open-export-btn");
    await app.waitFor("id:export-modal");

    await app.press("id:export-tab-srt");
    await app.waitUntil(() => app.texts().some((t) => t.includes("-->")));

    await app.press("id:export-tab-txt");
    await app.press("id:export-tab-md");
    await app.waitUntil(() => app.texts().some((t) => t.includes("# ")));

    await app.press("id:copy-export-btn");
    expect(app.clipboard()).toBeTruthy();

    await app.press("id:close-export-btn");
    await app.waitUntil(() => !app.shows("id:export-modal"));
  });

  test("manages floating caption HUD controls and keeps running in tray on main window close", async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1120,
      height: 740,
    });

    await app.waitFor("id:history-window-root");
    expect(app.window("caption-hud").state()).toBeNull();

    // Open HUD from toolbar, test its controls, and hide it
    await app.press("id:top-hud-toggle-btn");
    await app.waitFor("id:caption-hud");
    await app.press("id:hud-size-btn");
    await app.press("id:hud-opacity-btn");
    await app.waitFor("id:hud-opacity-slider");
    await app.waitUntil(() => app.texts().includes("55%"));
    const initialBackground = app.viewStyle("id:caption-hud")?.backgroundColor;
    await app.dragAndHold("label:背景不透明度", { x: -36 });
    const shownOpacity = app.texts().filter((text) => /^\d+%$/.test(text)).at(-1);
    expect(Number(shownOpacity?.slice(0, -1))).toBeLessThan(55);
    expect(app.viewStyle("id:caption-hud")?.backgroundColor).not.toEqual(initialBackground);
    await app.drop();
    expect(await EchoNative.getConfig()).toMatchObject({
      hudSolid: false,
      hudTranslucentOpacity: Number(shownOpacity?.slice(0, -1)),
    });
    await app.press("id:hud-opacity-btn");
    await app.waitUntil(() => !app.shows("id:hud-opacity-slider"));
    await app.press("id:hud-hide-btn");
    await app.waitUntil(() => app.window("caption-hud").state() === null);

    // Closing main window hides it instead of quitting (keepInBackground = true)
    await app.window("main").pressClose();
    await app.waitUntil(() => app.window("main").state() === null);
    expect(app.quit()).toBe(false);
  });

  test("renders colored PNG waveform tray icons for active volume levels", () => {
    expect(quantizeVolume(0)).toBe(0);
    expect(quantizeVolume(0.5)).toBe(3);
    expect(quantizeVolume(1)).toBe(6);

    // Smooth volume attacks faster than it releases and snaps near-zero noise to 0
    const attacked = smoothVolume(0, 0.8);
    expect(attacked).toBeGreaterThan(0.45);
    const released = smoothVolume(attacked, 0);
    expect(released).toBeGreaterThan(0.3);
    expect(smoothVolume(0.01, 0)).toBe(0);

    // Hysteresis prevents bouncing between buckets on tiny jitter around thresholds
    expect(quantizeVolumeWithHysteresis(0.03, 0)).toBe(1);
    expect(quantizeVolumeWithHysteresis(0.018, 1)).toBe(1);
    expect(quantizeVolumeWithHysteresis(0.01, 1)).toBe(0);

    // Idle mode keeps fallback SVG when quiet; recording/testing keep colored PNG frames
    expect(trayIconForBucket(0, "fallback.svg", "idle")).toBe("fallback.svg");
    const recQuiet = trayIconForBucket(0, "fallback.svg", "recording");
    const testQuiet = trayIconForBucket(0, "fallback.svg", "testing");
    expect(typeof recQuiet).toBe("string");
    expect((recQuiet as string).startsWith("data:image/png;base64,")).toBe(true);
    expect(typeof testQuiet).toBe("string");
    expect((testQuiet as string).startsWith("data:image/png;base64,")).toBe(true);

    const pngSig = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    for (let b = 1; b <= 6; b++) {
      const icon = trayIconForBucket(b, "fallback.svg", "recording");
      expect(typeof icon).toBe("string");
      const str = icon as string;
      expect(str.startsWith("data:image/png;base64,")).toBe(true);
      const bin = atob(str.slice("data:image/png;base64,".length));
      const head = Array.from({ length: 8 }, (_, i) => bin.charCodeAt(i));
      expect(head).toEqual(pngSig);
      expect(bin.slice(12, 16)).toBe("IHDR");
    }
  });
});
