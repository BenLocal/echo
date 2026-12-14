// Exercise real store commands with deterministic native completions, including
// the permission prompt that the synchronous NSH input driver must drain.
import assert from "node:assert/strict";
import { Application, EchoNative as host } from "./host.mjs";
const app = await import("../src/store/app.ts");
const listeners = new Map();
const emit = (name, event) => listeners.get(name)(JSON.stringify(event));
const tick = () => new Promise(resolve => setImmediate(resolve));
Object.assign(host, {
  init: async () => ({ config: {}, recoveredSessions: [] }),
  on: async (name, fn) => {
    listeners.set(name, fn);
    return () => listeners.delete(name);
  },
  listLocalModels: async () => [],
  getStorageStats: async () => ({}),
  listSessions: async () => [],
  getSessionSegments: async () => [],
  getWaveform: async () => [],
  pausePlayback: async () => {},
});
const initialLogin = Promise.withResolvers();
Application.launchAtLogin = () => initialLogin.promise;
await app.initApp();
assert.equal(listeners.size, 7);

let active = null, pending;
host.startAudioTest = async name => {
  await pending.promise;
  active = name;
  return { deviceName: name, sampleRate: 48000, channels: 1 };
};
host.stopAudioTest = async () => { active = null; };

let schedules = 0;
for (const issued of [false, true]) {
  for (const reject of issued ? [false, true] : [false]) {
    for (const reopen of [false, true]) {
      pending = Promise.withResolvers();
      const first = app.startAudioTest("old");
      if (issued) await tick();
      const closed = app.stopAudioTest();
      const old = pending;
      pending = Promise.withResolvers();
      const next = reopen && app.startAudioTest("new");
      if (issued && reject) old.reject(new Error("denied"));
      else old.resolve();
      await Promise.all([first, closed]);
      assert.equal(active, null);
      assert.equal(app.audioTestError(), null);
      assert.equal(app.audioTestInfo(), null);
      assert.equal(app.audioTestActive(), reopen);
      pending.resolve();
      await next;
      assert.equal(active, reopen ? "new" : null);
      if (reopen) {
        assert.equal(app.audioTestInfo().deviceName, "new");
        emit("audio_test_level", { level: 0.25, hasSignal: true });
        emit("audio_test_level", { level: 0, hasSignal: false, warningBadge: "silent" });
        assert(app.audioTestMeter().hasSignal);
        assert.equal(app.audioTestMeter().warningBadge, null);
        await app.stopAudioTest();
      }
      emit("audio_test_level", { level: 1, hasSignal: true });
      assert.equal(app.audioTestMeter().level, 0);
      assert.equal(active, null);
      schedules++;
    }
  }
}

console.log("Store input schedules checked:", schedules);

function* permutations(xs) {
  if (xs.length === 0) yield [];
  for (const x of xs) {
    for (const tail of permutations(xs.filter(y => y !== x))) yield [x, ...tail];
  }
}

// Six responses for three sessions may arrive in any order.
app.sessions.set([1, 2, 3].map(id => ({ id: String(id), durationMs: 10_000 })));
let selections = 0;
for (const order of permutations([0, 1, 2, 3, 4, 5])) {
  const gates = order.map(() => Promise.withResolvers());
  host.getSessionSegments = async id => {
    await gates[2 * id - 2].promise;
    return [{ id, sessionId: id, startMs: 2 * id, endMs: 2 * id + 100 }];
  };
  host.getWaveform = async id => {
    await gates[2 * id - 1].promise;
    return [Number(id)];
  };
  const requests = ["1", "2", "3"].map(app.selectSession);
  for (const index of order) {
    gates[index].resolve();
    await Promise.resolve();
    await Promise.resolve();
    assert(app.segments().every(s => s.id === "3"));
    assert([0.12, 3].includes(app.waveformBars()[0]));
  }
  await Promise.all(requests);
  assert.equal(app.segments()[0].id, "3");
  assert.deepEqual(app.waveformBars(), [3]);
  assert.equal(app.currentMs(), 6);
  selections++;
}
console.log("Store selection schedules checked:", selections);

// Drag or jump while the first play command is still pending.
// A stale command must never run after the final one.
for (let count = 1; count <= 80; count++) {
  const gate = Promise.withResolvers();
  const calls = [];
  const ids = [];
  host.playSegment = async (id, at, _speed, requestId) => {
    ids.push(requestId);
    assert.equal(id, "3");
    calls.push(at);
    await gate.promise;
  };
  const first = app.seekAndPlay(-5);
  await tick();
  const queued = Array.from({ length: count }, (_, i) => app.seekAndPlay(251 * (i + 1)));
  const stale = { sessionId: "3", currentMs: 44, isPlaying: true, requestId: ids[0] };
  emit("playback_progress", stale);
  assert.equal(app.currentMs(), Math.min(10_000, count * 251));
  gate.resolve();
  await Promise.all([first, ...queued]);
  emit("playback_progress", stale);
  const target = Math.min(10_000, count * 251);
  assert.deepEqual(calls, [0, target]);
  assert.equal(app.currentMs(), target);
  assert.equal(app.isPlaying(), target < 10_000);
  assert(Number.isSafeInteger(ids[1]) && ids[1] > ids[0]);
  if (target < 10_000) {
    const progress = { ...stale, currentMs: target + 1, requestId: ids[1] };
    emit("playback_progress", progress);
    assert.equal(app.currentMs(), target + 1);
    await app.togglePlayPause();
    emit("playback_progress", progress);
    assert.equal(app.isPlaying(), false);
  }
}
console.log("Store playback bursts checked:", 80);

// The summary and the final event see the same SQLite insert through separate
// channels. Both the open transcript and an off-screen recording must converge.
const history = { id: "older", durationMs: 5000, segmentCount: 0 };
const row = { id: 101, sessionId: "live", startMs: 50, endMs: 1500, text: "a", isBookmarked: false };
const summary = count => ({ id: "live", durationMs: 0, status: "recording", segmentCount: count });
host.startSession = async () => summary(0);
host.stopSession = async () => ({ ...summary(1), status: "completed", durationMs: 2500 });
host.getSessionSegments = async id => id === "live" ? [row] : [];
host.getWaveform = async () => [];
// The native recognizer can publish while startSession is still returning.
// Interim and final events use different subscriptions. Preserve each topic's
// order but allow a final to overtake its own interim.
let starts = 0;
const start = host.startSession;
for (const next of [false, true]) {
  const ops = ["started", "interim", "final", "duplicate", ...(next ? ["next"] : [])];
  for (const order of permutations(ops)) {
    if (order.indexOf("duplicate") < order.indexOf("final")) continue;
    if (next && order.indexOf("next") < order.indexOf("interim")) continue;
    const gate = Promise.withResolvers();
    const entered = Promise.withResolvers();
    host.startSession = () => { entered.resolve(); return gate.promise; };
    const opening = app.startRecording(true);
    await entered.promise;
    emit("transcript_final", { utteranceId: "stale", segment: { ...row, sessionId: "old" } });
    for (const op of order) {
      if (op === "started") {
        gate.resolve(summary(0));
        await opening;
      } else if (op === "interim" || op === "next") {
        emit("transcript_interim", { sessionId: "live", utteranceId: op, text: op, startMs: 0 });
      } else {
        emit("transcript_final", { utteranceId: "interim", segment: row });
      }
    }
    const why = order.join(" → ");
    assert.deepEqual(app.segments(), [row], why);
    assert.equal(app.interimText(), next ? "next" : "", why);
    assert.equal(app.sessions()[0].segmentCount, 1, why);
    await app.stopRecording();
    starts++;
  }
}
host.startSession = start;
console.log("Store start schedules checked:", starts);

let snapshots = 0;
for (const visible of [false, true]) {
  for (const duplicate of [false, true]) {
    for (const order of permutations(["read", "return", "insert", "event", ...(duplicate ? ["duplicate"] : [])])) {
      const before = (a, b) => order.indexOf(a) < order.indexOf(b);
      if (!before("read", "return") || !before("insert", "event") || duplicate && !before("event", "duplicate")) continue;
      const gate = Promise.withResolvers();
      let count = 0;
      host.listSessions = async () => {
        const list = [summary(count), history];
        await gate.promise;
        return list;
      };
      app.sessions.set([history]);
      await app.startRecording(true);
      assert.equal(app.recSessionId(), "live");
      if (!visible) await app.selectSession(history.id);
      let load;
      for (const op of order) {
        if (op === "read") { load = app.loadSessions(""); await tick(); }
        else if (op === "return") { gate.resolve(); await load; }
        else if (op === "insert") count++;
        else emit("transcript_final", { utteranceId: "u", segment: row });
      }
      const msg = JSON.stringify({ visible, order });
      const live = app.sessions().find(s => s.id === "live");
      assert.equal(live.segmentCount, 1, msg);
      assert.equal(live.durationMs, row.endMs, msg);
      assert.equal(app.segments().length, Number(visible), msg);
      await app.stopRecording();
      snapshots++;
    }
  }
}
console.log("Store live summary schedules checked:", snapshots);

// Completion or rename must survive a pending read of the earlier session.
for (const action of ["stop", "rename"]) {
  const ready = Promise.withResolvers();
  const reply = Promise.withResolvers();
  let stored = summary(0);
  host.listSessions = async () => {
    const snapshot = stored;
    ready.resolve();
    await reply.promise;
    return [snapshot, history];
  };
  host.stopSession = async () => (stored = { ...stored, status: "completed", durationMs: 2500 });
  host.renameSession = async (id, title) => {
    stored = { ...stored, title };
    return true;
  };
  await app.startRecording(true);
  const pending = app.loadSessions("");
  await ready.promise;
  if (action === "stop") await app.stopRecording();
  else await app.renameActiveSession("after read");
  reply.resolve();
  await pending;
  assert.deepEqual(app.sessions().find(s => s.id === "live"), stored, action);
  if (action !== "stop") await app.stopRecording();
}

// While an archive read is blocked, highlight only the completed query.
// When unblocked, search only for the last input and use its first snippet.
host.listSessions = async () => [history];
for (let count = 1; count <= 32; count++) {
  const gate = Promise.withResolvers();
  const seen = [];
  host.searchArchive = async q => {
    seen.push(q);
    if (q === "pending") await gate.promise;
    return { sessions: [history], hits: [q, "later"].map(text => ({ sessionId: history.id, text })) };
  };
  await app.loadSessions("old");
  app.updateSearchQuery("pending");
  await tick();
  for (let i = 1; i <= count; i++) app.updateSearchQuery("new " + i);
  const clear = count % 2 === 0;
  if (clear) app.updateSearchQuery("  ");
  assert.equal(app.matchedQuery(), "old");
  assert.equal(app.snippets().get(history.id), "old");
  gate.resolve();
  await tick();
  const latest = clear ? "" : "new " + count;
  assert.equal(app.matchedQuery(), latest);
  assert.equal(app.snippets().get(history.id), latest || undefined);
  assert.deepEqual(seen, ["old", "pending", ...(clear ? [] : [latest])]);
}
console.log("Store search bursts checked:", 32);

// Starting a recording from a filtered archive must reveal the first final
// segment even if a stale search completes later. A denied start leaves the
// existing view and any pending query in place.
let filters = 0;
for (const input of [null, "", "pending"]) {
  for (const marked of [false, true]) {
    for (const reject of [false, true]) {
      const gate = Promise.withResolvers();
      host.searchArchive = async q => {
        if (q === "pending") await gate.promise;
        return { sessions: [history], hits: [{ sessionId: history.id, text: q }] };
      };
      host.listSessions = async () => {
        await gate.promise;
        return reject ? [history] : [summary(1), history];
      };
      app.onlyBookmarked.set(marked);
      app.updateSearchQuery("old");
      await tick();
      if (input !== null) {
        app.updateSearchQuery(input);
        await tick();
      }
      host.startSession = reject ? async () => { throw new Error("denied"); } : start;
      await app.startRecording(true);
      assert.equal(app.searchQuery(), reject ? input ?? "old" : "");
      assert.equal(app.matchedQuery(), reject ? "old" : "");
      assert.equal(app.onlyBookmarked(), reject && marked);
      if (!reject) emit("transcript_final", { utteranceId: "first", segment: row });
      gate.resolve();
      await tick();
      assert.equal(app.matchedQuery(), app.searchQuery());
      if (reject) {
        assert.equal(app.activeSessionId(), history.id);
      } else {
        assert.deepEqual(app.segments(), [row]);
        assert.deepEqual(app.sessions().map(s => s.id), ["live", history.id]);
        assert.equal(app.snippets().size, 0);
        await app.stopRecording();
      }
      filters++;
    }
  }
}
console.log("Store recording filter schedules checked:", filters);

let saved, writing = 0, maxWriting = 0;
host.saveConfig = async cfg => {
  maxWriting = Math.max(maxWriting, ++writing);
  await tick();
  saved = cfg;
  writing--;
};
// The first login preference read may arrive after a user action.
let login = false;
const loginChanges = [];
Application.setLaunchAtLogin = async value => {
  await tick();
  login = value;
  loginChanges.push(value);
};
Application.launchAtLogin = async () => login;
const clicked = app.toggleAutoLaunch();
await tick();
await tick();
initialLogin.resolve(false);
await clicked;
await tick();
assert.equal(app.autoLaunch(), true);
assert.equal(saved.autoLaunch, login);
for (let count = 1; count <= 12; count++) {
  const previous = login;
  loginChanges.length = 0;
  const actions = Array.from({ length: count }, () => app.toggleAutoLaunch());
  await app.finishRecordingAndSettings();
  assert.deepEqual(loginChanges, Array.from({ length: count }, (_, i) => i % 2 ? previous : !previous));
  assert.equal(app.autoLaunch(), login);
  assert.equal(saved.autoLaunch, login);
  await Promise.all(actions);
}
console.log("Store login preference schedules checked:", 13);

// Cloud audio publication unblocks recording while the provider can still
// revise the last sentence. Quitting must join the outstanding stop promise.
host.startSession = start;
host.listSessions = async () => [summary(0)];
for (const restart of [false, true]) {
  const tail = Promise.withResolvers();
  let stops = 0;
  let rows = [];
  host.getSessionSegments = async id => id === "live" ? rows : [];
  host.stopSession = id => {
    stops++;
    return id === "live" ? tail.promise : Promise.resolve({ ...summary(0), id, status: "completed" });
  };
  await app.startRecording(true);
  emit("transcript_interim", { sessionId: "live", utteranceId: "tail", text: "last", startMs: 0 });
  const stopped = app.stopRecording();
  const repeated = app.stopRecording();
  await tick();
  assert.equal(app.recState(), "saving");
  emit("audio_level", { sessionId: "live", level: 1, elapsedMs: 5000 });
  assert.equal(app.audioLevel(), 0);
  const saved = { ...summary(0), status: "completed", durationMs: 500 };
  emit("session_state", { sessionId: "other", state: "audio_saved", session: { ...saved, id: "other" } });
  await tick();
  assert.equal(app.recState(), "saving");
  emit("session_state", { sessionId: "live", state: "audio_saved", session: saved });
  await Promise.all([stopped, repeated]);
  assert.equal(stops, 1);
  assert.equal(app.recState(), "idle");
  assert.equal(app.recSessionId(), null);
  assert.deepEqual(app.transcribing(), ["live"]);
  assert.equal(app.interimText(), "last");
  if (restart) {
    host.startSession = async () => ({ ...summary(0), id: "next" });
    await app.startRecording(true);
    emit("transcript_interim", { sessionId: "next", utteranceId: "new", text: "fresh", startMs: 0 });
  }
  rows = [row];
  emit("transcript_final", { utteranceId: "tail", segment: row });
  assert.deepEqual(app.segments(), restart ? [] : rows);
  let quit = false;
  if (!restart) void app.finishRecordingAndSettings().then(() => { quit = true; });
  await tick();
  assert(!quit);
  tail.resolve({ ...saved, segmentCount: 1 });
  await tick();
  assert.equal(app.sessions().find(s => s.id === "live").segmentCount, 1);
  assert.deepEqual(app.transcribing(), []);
  assert.equal(app.interimText(), restart ? "fresh" : "");
  if (restart) {
    assert.equal(app.recSessionId(), "next");
    await app.stopRecording();
  } else assert(quit);
  host.startSession = start;
}
console.log("Cloud stop, immediate restart and quit verified");

// Explicitly clearing a field is different from the initial default.
const optional = "Extra service";
app.cloudPlugins.set([{ name: optional, fields: [] }]);
for (let mask = 0; mask < 64; mask++) {
  const builtIn = app.builtinCloudProviders[mask % 2];
  const url = "wss://test.invalid/" + mask;
  const edits = [
    ["cloudProvider", builtIn], ["cloudEndpoint", url],
    ["cloudProvider", optional], ["cloudEndpoint", url + "/other"],
    ["cloudProvider", builtIn], ["cloudEndpoint", ""],
  ];
  for (const [i, [field, value]] of edits.entries()) {
    if (field === "cloudProvider") app.selectCloudProvider(value);
    else app.persistCloudSetting("endpoint", value);
    assert.equal(field === "cloudProvider" ? app.cloudProvider() : app.cloudSettingValue("endpoint"), value);
    if (app.cloudProvider() === optional) assert.equal(app.cloudConnection().cloudApiKey, undefined);
    if (mask & (1 << i)) await tick();
  }
  await app.finishRecordingAndSettings();
  assert.equal(saved.cloudEndpoint, "");
  assert.equal(saved.cloudPluginSettings[optional].endpoint, url + "/other");
  assert.equal(saved.cloudProvider, builtIn);
}
assert.equal(maxWriting, 1);
console.log("Store cloud field schedules checked:", 64);

// Plugins can share a field name without sharing the stored value.
const fields = [{ key: "region", label: "Region", inputType: "text", required: true, placeholder: "" }];
app.cloudPlugins.set([{ name: optional, fields }, { name: "Second", fields }]);
for (const [name, region] of [[optional, "east"], ["Second", "west"]]) {
  app.selectCloudProvider(name);
  assert.deepEqual(app.cloudSettingFields(), fields);
  assert.equal(app.cloudSettingValue("region"), "");
  await app.persistCloudSetting("region", region);
}
let tested;
host.testCloudConnection = async (...args) => {
  tested = args;
  return { message: "ok" };
};
await app.testCloudAsr();
assert.deepEqual(tested, ["Second", "", "", undefined, { region: "west" }]);
app.selectCloudProvider(optional);
assert.equal(app.cloudConnection().cloudPluginSettings.region, "east");
await app.finishRecordingAndSettings();
assert.equal(saved.cloudPluginSettings.Second.region, "west");

// Yesterday follows the local calendar, including short or long days.
const initialZone = process.env.TZ;
try {
  for (const zone of ["Asia/Shanghai", "America/New_York", "Europe/Berlin", "Australia/Lord_Howe"]) {
    process.env.TZ = zone;
    for (let day = 1; day <= 366; day++) {
      const noon = new Date(2024, 0, day, 12);
      const yesterday = new Date(2024, 0, day - 1).getTime();
      const midnight = new Date(2024, 0, day).getTime();
      for (const [time, group] of [[yesterday - 1, "更早"], [yesterday, "昨天"],
                                    [midnight - 1, "昨天"], [midnight, "今天"]]) {
        assert.equal(app.formatDateGroup(time, noon), group, zone + " " + new Date(time));
      }
    }
  }
} finally {
  if (initialZone === undefined) delete process.env.TZ;
  else process.env.TZ = initialZone;
}
console.log("Store calendar boundaries checked:", 4 * 366 * 4);

// A platform quit listener has a short deadline. The explicit request must
// wait for the delayed stop exactly once, including a second quit shortcut.
const quitTail = Promise.withResolvers();
let quitCount = 0;
Application.quit = () => { quitCount++; };
host.stopSession = () => quitTail.promise;
host.startSession = start;
await app.startRecording(true);
app.requestQuit();
app.requestQuit();
await tick();
const quitSummary = { ...summary(0), status: "completed", durationMs: 1000 };
emit("session_state", { sessionId: "live", state: "audio_saved", session: quitSummary });
await tick();
assert.equal(app.recState(), "idle");
await app.startRecording(true);
assert.equal(app.recSessionId(), null);
assert.equal(quitCount, 0);
quitTail.resolve(quitSummary);
await tick();
assert.equal(quitCount, 1);

app.disposeAppListeners();
assert.equal(listeners.size, 0);
