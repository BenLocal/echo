import { EchoNative } from "echo-native";
import { open, test } from "nsh/test";

test("long transcript ready", async () => {
  const start = Date.now();
  const app = await open("./App.tsx", { platform: "macos", width: 1120, height: 740 });
  await app.waitFor("id:segment-row-1", { timeout: 55_000 });
  const ready = Date.now() - start;
  const nodes = app.texts().length;
  console.log("First page (ms)", ready, "text nodes", nodes);
  const toggle = Date.now();
  await app.press("id:filter-bookmark-btn");
  await app.waitUntil(() => !app.shows("id:segment-row-2"));
  console.log("Bookmark filter (ms)", Date.now() - toggle);
  if (timingOnly) return;
  if (nodes > 500) throw Error("Transcript was not virtualized");
  await app.press("id:filter-bookmark-btn");
  await app.waitFor("id:segment-row-2");
  await app.scroll("id:transcript-list", 3600);
  const targets = app.texts().flatMap(text => {
    const match = /^字幕内容 (\d+) 记录$/.exec(text);
    if (!match) return [];
    const id = Number(match[1]);
    const row = app.layout("id:segment-row-" + id);
    return row && !row.hidden && !row.clipped && row.y > 210 && row.y < 645 ? [id] : [];
  });
  console.log("Visible IDs after scroll", JSON.stringify(targets));
  if (!targets.length || targets[0] <= 20) throw Error("Recycled rows missing");
  const target = targets[0];
  const before = (target - 1) % 25 === 0;
  await app.press("id:segment-bookmark-" + target);
  const after = (await EchoNative.getSessionSegments("test"))[target - 1].isBookmarked;
  if (before === after) throw Error("Recycled bookmark did not target row");
  await app.press("id:segment-delete-" + target);
  await app.waitUntil(() => !app.shows("id:segment-row-" + target));
  const rows = await EchoNative.getSessionSegments("test");
  if (rows.some(r => r.id === target) || !rows.some(r => r.id === target + 1)) throw Error("Incorrect deletion");
}, 80_000);
