import { open, test } from "nsh/test";

test("search and reset an archive of 400 sessions", async () => {
  const app = await open("./App.tsx", { platform: "macos", width: 1120, height: 740 });
  await app.waitFor("id:segment-row-1");
  const nodes = app.texts().length;
  console.log("Sidebar and transcript nodes", nodes);
  if (nodes > 250) throw Error("Expected only the visible sessions and transcript rows");
  await app.scroll("id:session-list", 1200);
  if (!app.texts().some(t => /^历史会话 \d+$/.test(t) && Number(t.slice(5)) > 24)) {
    throw Error("Cannot scroll archive");
  }
  // The target is absent from the unfiltered first page. Earlier prefixes
  // match hundreds of sessions and must not replace the final response.
  for (const id of [357, 215, 399]) {
    const start = Date.now();
    await app.type("id:search-input", "历史会话 " + id);
    await app.waitFor("id:session-item-old" + id);
    await app.waitUntil(() => app.texts().includes("命中 1 个会话"));
    if (app.shows("id:segment-row-1")) throw Error("Stale transcript");
    const matched = Date.now();
    await app.press("id:search-clear-btn");
    await app.waitFor("id:session-item-test");
    await app.waitFor("id:segment-row-1");
    console.log("Search (ms)", matched - start, "clear and reload (ms)", Date.now() - matched);
  }
}, 30_000);
