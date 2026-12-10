import { describe, expect, open, test } from "nsh/test";
import {
  quantizeVolume,
  quantizeVolumeWithHysteresis,
  smoothVolume,
  trayIconForBucket,
} from "./components/trayMeter";

describe("Echo desktop application", () => {
  test("loads demo sessions, filters by FTS search, and toggles bookmarks", async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1120,
      height: 740,
    });

    await app.waitFor("id:history-window-root");
    await app.waitUntil(() => app.shows("id:load-demo-btn") || app.shows("id:playback-clock"));

    if (app.shows("id:load-demo-btn")) {
      await app.press("id:load-demo-btn");
    }

    await app.waitFor("id:playback-clock");
    await app.waitUntil(() => !app.texts().includes("0 个会话"));

    // Search via FTS / substring and clear
    await app.type("id:search-input", "Symphonia");
    await app.waitUntil(() => app.texts().some((t) => t.includes("命中")));
    await app.press("id:search-clear-btn");
    await app.waitUntil(() => !app.texts().some((t) => t.includes("命中")));

    // Toggle bookmark filter
    await app.press("id:filter-bookmark-btn");
    await app.press("id:filter-bookmark-btn");

    // Delete an individual segment from a session and verify segment count decreases
    await app.press("id:session-item-sess_standup");
    await app.waitUntil(() => app.texts().includes("3 句"));
    await app.press("label:删除录音片段 >> nth=0");
    await app.waitUntil(() => app.texts().includes("2 句"));
    await app.press("id:session-item-sess_echo_arch");
  });

  test("navigates all 4 settings tabs, toggles dark/light theme, and opens export modal", async () => {
    const app = await open("./App.tsx", {
      platform: "macos",
      width: 1120,
      height: 740,
    });

    await app.waitFor("id:history-window-root");
    await app.waitUntil(() => app.shows("id:load-demo-btn") || app.shows("id:playback-clock"));

    if (app.shows("id:load-demo-btn")) {
      await app.press("id:load-demo-btn");
      await app.waitFor("id:playback-clock");
    }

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

    // Settings 4 tabs & theme switch
    await app.press("id:open-settings-btn");
    await app.waitFor("id:settings-view");

    await app.press("id:theme-light-btn");
    await app.press("id:theme-dark-btn");

    await app.press("id:settings-tab-audio");
    await app.waitUntil(() => app.texts().some((t) => t.includes("音频配置")));
    await app.waitFor("id:audio-test-card");
    await app.waitFor("id:audio-test-btn");

    await app.press("id:settings-tab-asr");
    await app.waitUntil(() => app.texts().some((t) => t.includes("语音转写设置")));

    await app.press("id:settings-tab-storage");
    await app.waitUntil(() => app.texts().some((t) => t.includes("存储与快捷键")));

    await app.press("id:settings-back-btn");
    await app.waitUntil(() => !app.shows("id:settings-view"));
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
