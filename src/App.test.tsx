import { describe, expect, open, test } from "nsh/test";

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
});
