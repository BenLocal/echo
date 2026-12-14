import { EchoNative, type StartSessionRequest } from "echo-native";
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
  for (const [platform, width, height] of [
    ["linux", undefined, undefined], ["linux", 780, 520], ["windows", 900, 640], ["macos", 1380, 865],
  ] as const) {
    test(`fills the main and HUD content bounds on ${platform} at ${width ? width + "x" + height : "default size"}`, async () => {
      const app = await open("./App.tsx", { platform, width, height });
      await app.waitFor("id:history-window-root");
      expect(app.texts().includes(platform === "macos" ? "⌘K" : "Ctrl+K")).toBe(true);
      await app.press("id:top-hud-toggle-btn");
      await app.waitFor("id:caption-hud");
      // Exercise both directions of the GTK content-size transition, including odd widths.
      const widths = new Set<number>();
      for (let n = 0; n <= 8; n++) {
        if (n) await app.setViewport(780 + (n * 193) % 661, 540 + (n * 113) % 381);
        widths.add(app.window("main").state()!.contentBounds.size.width);
        for (const [window, root] of [["main", "history-window-root"], ["caption-hud", "caption-hud"]]) {
          const size = app.window(window).state()!.contentBounds.size;
          const layout = app.layout("id:" + root)!;
          expect(Math.abs(layout.width - size.width)).toBeLessThanOrEqual(1);
          expect(Math.abs(layout.height - size.height)).toBeLessThanOrEqual(1);
        }
        for (const edge of ["right", "bottom", "corner"]) {
          const grip = app.layout("id:hud-resize-" + edge)!;
          expect(grip.width).toBeGreaterThan(0);
          expect(grip.height).toBeGreaterThan(0);
          expect(grip.clipped || grip.hidden).toBe(false);
        }
      }
      expect(widths.size).toBeGreaterThan(1);
      await app.press("id:hud-hide-btn");
      await app.press("id:source-toggle-btn");
      await app.waitUntil(() => app.texts().includes("麦 + 系统"));
      expect((await EchoNative.getConfig()).inputSource).toBe("mixed");
      await app.press("id:source-toggle-btn");
      await app.waitUntil(() => app.texts().includes("麦"));
      expect((await EchoNative.getConfig()).inputSource).toBe("mic");
      await app.press("id:open-settings-btn");
      await app.press("id:settings-tab-storage");
      await app.waitFor("id:rebuild-fts-btn");
      const keys = app.texts();
      for (const modifier of platform === "macos" ? ["⌘", "⇧"] : ["Ctrl", "Shift"]) {
        expect(keys.includes(modifier)).toBe(true);
      }
    });
  }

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

    for (const appearance of ["light", "dark"]) {
      await app.press("id:theme-" + appearance + "-btn");
      expect((await EchoNative.getConfig()).theme).toBe(appearance);
    }

    await app.press("id:settings-tab-audio");
    await app.waitUntil(() => app.texts().some((t) => t.includes("音频配置")));
    await app.waitFor("id:audio-test-card");
    await app.waitFor("id:audio-test-btn");
    expect((await EchoNative.getConfig()).echoCancellation ?? null).toBeNull();
    for (const [mode, enabled] of [["off", false], ["on", true], ["auto", null]] as const) {
      await app.press("id:echo-cancellation-" + mode);
      expect((await EchoNative.getConfig()).echoCancellation ?? null).toBe(enabled);
    }
    await app.press("id:mic-noise-on");
    expect((await EchoNative.getConfig()).micNoiseSuppression).toBe(true);
    await app.press("id:mic-noise-off");
    expect((await EchoNative.getConfig()).micNoiseSuppression).toBe(false);
    expect((await EchoNative.getConfig()).autoGain).toBe(true);
    await app.press("id:auto-gain-off");
    expect((await EchoNative.getConfig()).autoGain).toBe(false);
    await app.drag("label:麦克风音量", { x: 30 });
    const levels = await EchoNative.getConfig();
    expect(levels.micVolume).toBeGreaterThan(100);
    expect(levels.systemVolume).toBe(100);
    await app.drag("label:系统音量", { x: -30 });
    expect((await EchoNative.getConfig()).systemVolume).toBeLessThan(100);
    await app.press("id:auto-gain-on");
    await EchoNative.saveConfig({ ...levels, micVolume: 100, autoGain: true });

    await app.press("id:settings-tab-asr");
    await app.waitUntil(() => app.texts().some((t) => t.includes("语音转写设置")));

    const models = await EchoNative.listLocalModels();
    for (const model of models.slice().reverse()) {
      expect(app.shows("id:download-" + model.id)).toBe(!model.downloaded);
      if (!model.downloaded) {
        const button = app.layout("id:download-" + model.id)!;
        expect(button.width).toBeGreaterThan(0);
        expect(button.clipped || button.hidden).toBe(false);
      }
      await app.press("id:select-" + model.id);
      const label = model.name + (model.downloaded ? "" : "（未安装）");
      await app.waitUntil(() => app.texts().filter((t) => t === label).length === (model.downloaded ? 2 : 1));
      expect((await EchoNative.getConfig()).localModel).toBe(model.id);
    }

    await app.drag("label:VAD 断句静默阈值", { x: 48 });
    const vad = (await EchoNative.getConfig()).vadSilenceMs;
    expect(vad).toBeGreaterThan(1000);
    expect(vad % 100).toBe(0);
    await app.waitUntil(() => app.texts().some((t) => t.includes(String(vad) + " ms")));

    await app.press("id:settings-tab-storage");
    await app.waitUntil(() => app.texts().some((t) => t.includes("存储与快捷键")));
    expect(app.shows("id:settings-load-demo-btn")).toBe(false);

    await app.press("id:settings-back-btn");
    await app.waitUntil(() => !app.shows("id:settings-view"));
  });

  test("caption preview follows HUD size and background with inline pending text", async () => {
    const app = await open("./App.tsx", { platform: "macos", width: 1120, height: 740 });
    await app.waitFor("id:top-hud-toggle-btn");
    await app.press("id:top-hud-toggle-btn");
    await app.waitFor("id:caption-hud");
    await app.press("id:open-settings-btn");
    await app.waitFor("id:caption-preview-text");
    expect(app.texts().some((text) => text.includes("上一句字幕效果。 这是正在流式识别"))).toBe(true);
    for (const choice of ["暗黑", "实色", "浅色", "半透明"]) {
      await app.press(choice);
      const background = app.viewStyle("id:caption-hud")?.backgroundColor;
      expect(background).toBeTruthy();
      expect(app.viewStyle("id:caption-preview")?.backgroundColor).toEqual(background);
    }
    let height = 0;
    for (const size of ["S", "M", "L"]) {
      await app.press(size);
      const preview = app.layout("id:caption-preview-text")!;
      expect(preview.hidden || preview.clipped).toBe(false);
      expect(preview.height).toBeGreaterThan(height);
      height = preview.height;
    }
    await app.press("M");
    await app.press("id:hud-hide-btn");
  });

  test("missing model downloads independently of selection and supports retry", async () => {
    const before = (await EchoNative.getConfig()).localModel;
    const models = (await EchoNative.listLocalModels()).map((m) => ({ ...m, downloaded: false }));
    let calls = 0;
    const app = await open("./App.tsx", {
      platform: "macos", width: 1120, height: 740,
      modules: { "echo-native": {
        "EchoNative.listLocalModels": () => models,
        "EchoNative.downloadLocalModel": async (id: string) => {
          if (++calls === 1) throw new Error("offline");
          models.find((m) => m.id === id)!.downloaded = true;
        },
      } },
    });
    await app.waitFor("id:open-settings-btn");
    await app.press("id:open-settings-btn");
    await app.press("id:settings-tab-asr");
    await app.waitFor("id:download-paraformer");
    await app.press("id:download-paraformer");
    await app.waitUntil(() => app.texts().includes("重试"));
    await app.press("id:download-paraformer");
    await app.waitUntil(() => app.texts().includes("已安装"));
    expect(calls).toBe(2);
    expect(app.shows("id:download-paraformer")).toBe(false);
    expect((await EchoNative.getConfig()).localModel).toBe(before);
  });

  test("switching providers keeps rapidly entered credentials in their own fields", async () => {
    const app = await open("./App.tsx", { platform: "macos", width: 1220, height: 950 });
    await app.waitFor("id:open-settings-btn");
    const { config, cloudPlugins } = await EchoNative.init();
    try {
      await app.press("id:open-settings-btn");
      await app.press("id:settings-tab-asr");
      await app.press("id:asr-cloud");
      await app.press("id:cloud-provider-0");
      await app.clear("id:cloudEndpoint");
      await app.type("id:cloudApiKey", "test-builtin");
      await app.press("id:cloud-provider-1");
      expect((await EchoNative.getConfig()).cloudEndpoint).toBe("");
      expect((await EchoNative.getConfig()).cloudApiKey).toBe("test-builtin");
      expect(app.shows("id:cloudApiSecret")).toBe(false);
      const index = cloudPlugins.findIndex((plugin) => plugin.name === "讯飞转写");
      if (index >= 0) {
        const provider = index + 2;
        await app.press("id:cloud-provider-" + provider);
        await app.waitFor("id:cloudApiSecret");
        await app.type("id:cloudApiKey", "test-optional");
        await app.type("id:cloudApiSecret", "test-secret");
        for (const i of [0, provider, 1, provider, 0]) {
          await app.press("id:cloud-provider-" + i);
          const saved = await EchoNative.getConfig();
          expect(saved.cloudApiKey).toBe("test-builtin");
          expect(saved.cloudPluginSettings["讯飞转写"].apiKey).toBe("test-optional");
          expect(saved.cloudPluginSettings["讯飞转写"].apiSecret).toBe("test-secret");
          expect(app.shows("id:cloudApiSecret")).toBe(i === provider);
        }
      }
      await app.press("id:asr-local");
    } finally {
      await EchoNative.saveConfig(config);
    }
  }, 25_000);

  test("switching panes and closing settings release the test input", async () => {
    const calls: string[] = [];
    const app = await open("./App.tsx", {
      platform: "macos", width: 1120, height: 740,
      modules: { "echo-native": {
        "EchoNative.startAudioTest": async () => {
          calls.push("start");
          return { deviceName: "Test input", sampleRate: 48000, channels: 1, permission: "authorized" };
        },
        "EchoNative.stopAudioTest": () => { calls.push("stop"); },
      } },
    });
    await app.waitFor("id:open-settings-btn");
    await app.press("id:open-settings-btn");
    await app.press("id:settings-tab-audio");
    await app.press("id:audio-test-btn");
    await app.waitUntil(() => calls.length === 1);
    await app.press("id:settings-tab-general");
    await app.press("id:settings-tab-audio");
    expect(app.texts().includes("开始测试")).toBe(true);
    await app.press("id:audio-test-btn");
    await app.waitUntil(() => app.texts().some(t => t.includes("Test input")));
    await app.press("id:open-settings-btn");
    await app.waitFor("id:empty-record-btn");
    await app.press("id:open-settings-btn");
    await app.press("id:audio-test-btn");
    await app.waitUntil(() => app.texts().some(t => t.includes("Test input")));
    await app.window("main").pressClose();
    await app.waitUntil(() => app.window("main").state() === null);
    expect(calls).toEqual(["start", "stop", "start", "stop", "start", "stop"]);
  });

  test("searches recorded sessions, toggles playback mute, deletes segments, and exports", async () => {
    const plays: { session: string; at: number; requestId: number }[] = [];
    const app = await open("./App.tsx", {
      platform: "macos", width: 1120, height: 740,
      modules: { "echo-native": {
        "EchoNative.startSession": (req: StartSessionRequest) =>
          EchoNative.startSession({ ...req, simulateInput: true }),
        "EchoNative.playSegment": (session: string, at: number, rate: number, requestId: number) => {
          plays.push({ session, at, requestId });
          return EchoNative.playSegment(session, at, rate, requestId);
        },
      } },
    });
    await app.waitFor("id:empty-record-btn");
    const config = await EchoNative.getConfig();
    await app.type("id:search-input", "unrelated archive filter");
    await app.waitUntil(() => app.texts().includes("命中 0 个会话"));
    await app.press("id:empty-record-btn");
    await app.waitFor("id:hud-stop-btn");
    expect(app.shows("id:search-clear-btn")).toBe(false);
    await app.waitFor("id:live-interim-row");
    await app.press("id:hud-pause-btn");
    await app.waitUntil(() => app.texts().includes("已暂停"));
    const [created] = await EchoNative.listSessions(null, 1, 0);
    expect(created.status).toBe("paused");
    expect(app.shows("id:session-delete-" + created.id)).toBe(false);
    await expect(EchoNative.deleteSession(created.id)).rejects.toThrow();
    await app.press("id:hud-pause-btn");
    await app.waitUntil(() => app.texts().includes("监听中"));
    const engine = await EchoNative.getRecordingAsrEngine(created.id);
    expect(engine).toBeTruthy();
    await EchoNative.saveConfig({ ...config, micNoiseSuppression: true, autoGain: false, micVolume: 150, systemVolume: 50 });
    const enabled = await waitForSegments(created.id, 1);
    expect(enabled.length).toBeGreaterThanOrEqual(1);
    await app.waitFor("id:segment-row-" + enabled[0].id);
    await EchoNative.saveConfig({ ...config, micNoiseSuppression: false });
    expect(await EchoNative.getRecordingAsrEngine(created.id)).toBe(engine);
    const disabled = await waitForSegments(created.id, enabled.length + 1);
    expect(disabled.length).toBeGreaterThan(enabled.length);
    await app.press("id:hud-stop-btn");
    await app.waitFor("id:session-delete-" + created.id);
    expect(app.shows("id:hud-stop-btn")).toBe(false);
    expect(app.shows("id:hud-pause-btn")).toBe(false);
    expect(app.shows("id:hud-timer")).toBe(false);

    await app.press("id:hud-hide-btn");
    const finalSegs = await EchoNative.getSessionSegments(created.id);

    await app.waitFor("id:history-window-root");
    await app.waitFor("id:playback-clock");
    await app.waitUntil(() => !app.texts().includes("0 个会话"));

    // Count real pointer dispatches at the native boundary, without playing sound.
    const wave = "id:waveform-timeline";
    const [finished] = await EchoNative.listSessions(null, 1, 0);
    const width = app.layout(wave)!.width;
    const progress = new Map<number, number>();
    const off = await EchoNative.on("playback_progress", (raw) => {
      const ev = JSON.parse(raw);
      if (ev.sessionId === created.id && !progress.has(ev.requestId)) progress.set(ev.requestId, ev.currentMs);
    });
    await EchoNative.setPlaybackVolume(0);
    try {
      for (const x of [0, -50, 94, -14]) {
        const before = plays.length;
        await app.dragAndHold(wave, { x });
        expect(plays.length).toBe(before);
        await app.drop();
        expect(plays.length).toBe(before + 1);
        const { session, at, requestId } = plays[before];
        expect(session).toBe(created.id);
        expect(requestId).toBeGreaterThan(plays[before - 1]?.requestId ?? 0);
        await app.waitUntil(() => progress.get(requestId) === at);
        expect(at).toBeGreaterThan(0);
        expect(at).toBeLessThan(finished.durationMs);
        expect(Math.abs(at / finished.durationMs - (0.5 + x / width))).toBeLessThan(0.01);
      }
    } finally {
      off();
      await EchoNative.pausePlayback();
      await EchoNative.setPlaybackVolume(1);
    }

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

    for (const x of [-30, -16, 18]) {
      await app.drag("label:播放音量", { x });
      const label = app.texts().find((t) => /^\d+%$/.test(t))!;
      const value = Number(label.slice(0, -1));
      expect(value).toBeGreaterThan(0);
      expect(value).toBeLessThan(100);
      expect(value % 5).toBe(0);
      await app.press("id:playback-mute-btn");
      await app.waitUntil(() => app.texts().includes("0%"));
      await app.press("id:playback-mute-btn");
      await app.waitUntil(() => app.texts().includes(label));
    }

    // Delete an individual segment and verify count drops by 1
    const beforeCount = finalSegs.length;
    await app.waitUntil(() => app.texts().includes(`${beforeCount} 句`));
    const target = finalSegs.find((s) => s.text.includes("cpal"))!;
    await app.press("id:segment-delete-" + target.id);
    await app.waitUntil(() => !app.shows("id:segment-row-" + target.id));
    expect((await EchoNative.searchSegments("cpal", created.id)).length).toBe(0);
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
    await app.press("id:session-delete-" + created.id);
    await app.waitFor("id:empty-workspace");
    expect((await EchoNative.getSessionSegments(created.id)).length).toBe(0);
  }, 30000);

  test("manages floating caption HUD controls and keeps running in tray on main window close", async () => {
    await EchoNative.saveConfig({
      ...await EchoNative.getConfig(), theme: "dark", hudSolid: false, hudTranslucentOpacity: null,
    });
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
    const beforeDrag = await EchoNative.getConfig();
    const initialBackground = app.viewStyle("id:caption-hud")?.backgroundColor;
    await app.dragAndHold("label:背景不透明度", { x: -36 });
    const shownOpacity = app.texts().filter((text) => /^\d+%$/.test(text)).at(-1);
    expect(Number(shownOpacity?.slice(0, -1))).toBeLessThan(55);
    expect(app.viewStyle("id:caption-hud")?.backgroundColor).not.toEqual(initialBackground);
    // A drag is only a preview until the pointer is released.
    expect((await EchoNative.getConfig()).hudTranslucentOpacity).toBe(beforeDrag.hudTranslucentOpacity);
    await app.drop();
    expect(await EchoNative.getConfig()).toMatchObject({
      hudSolid: false,
      hudTranslucentOpacity: Number(shownOpacity?.slice(0, -1)),
    });
    for (const [x, solid] of [[200, true], [-200, false], [200, true], [-100, false]] as const) {
      await app.drag("label:背景不透明度", { x });
      const saved = await EchoNative.getConfig();
      expect(saved.hudSolid).toBe(solid);
      const value = solid ? 100 : saved.hudTranslucentOpacity;
      expect(app.texts().includes(value + "%")).toBe(true);
    }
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
