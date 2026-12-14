import { Clipboard, computed, setColorScheme, signal } from "nsh";
import { Application, isAvailable as isDesktopAvailable } from "nsh/desktop";
import {
  EchoNative,
  type AppConfig,
  type AudioDeviceDto,
  type AudioTestStatusDto,
  type CloudPluginDto,
  type CloudSettingFieldDto,
  type ExportPreviewDto,
  type LocalModelDto,
  type SegmentDto,
  type SessionSummary,
  type StorageStatsDto,
} from "echo-native";
import { palette } from "./theme";
import {
  acceptsProgress, appendFinal, clamp, commandQueue, latestRequest, TranscriptEdits,
  nextSecond, opacityPercent, segmentLookup,
} from "./timeline";

export type SettingsTab = "general" | "audio" | "asr" | "storage";
export type RecState = "idle" | "recording" | "paused" | "saving";
export type HudSize = "sm" | "md" | "lg";
export type ExportFormat = "md" | "srt" | "txt";

export const builtinCloudProviders = ["FunASR WS", "Deepgram WS"] as const;

const DEFAULT_CONFIG = {
  theme: "dark",
  hudSize: "md",
  hudSolid: false,
  hudTranslucentOpacity: null as number | null,
  finalCaptionColor: null as string | null,
  pendingCaptionColor: null as string | null,
  keepInBackground: true,
  autoLaunch: false,
  inputSource: "mic",
  micDevice: "default",
  micNoiseSuppression: false,
  autoGain: true,
  micVolume: 100,
  systemVolume: 100,
  echoCancellation: null as boolean | null,
  audioCodec: "FLAC 16kHz",
  asrMode: "local",
  localModel: "sensevoice",
  vadSilenceMs: 800,
  cloudProvider: builtinCloudProviders[0] as string,
  cloudEndpoint: "wss://dashscope.aliyuncs.com/api-ws/v1/inference",
  cloudApiKey: "",
  cloudPluginSettings: {},
} as const satisfies AppConfig;

function normalizeConfig(cfg: Partial<AppConfig>) {
  return {
    ...DEFAULT_CONFIG,
    ...cfg,
    theme: cfg.theme === "light" ? "light" : "dark",
    hudSize: cfg.hudSize === "sm" || cfg.hudSize === "lg" ? cfg.hudSize : "md",
    hudSolid: Boolean(cfg.hudSolid),
    hudTranslucentOpacity: cfg.hudTranslucentOpacity == null ? null : Math.min(opacityPercent(cfg.hudTranslucentOpacity), 99),
    finalCaptionColor: cfg.finalCaptionColor ?? null,
    pendingCaptionColor: cfg.pendingCaptionColor ?? null,
    inputSource: cfg.inputSource === "mixed" ? "mixed" : "mic",
    micDevice: cfg.micDevice || "default",
    micVolume: clamp(Math.round(cfg.micVolume ?? 100), 200),
    systemVolume: clamp(Math.round(cfg.systemVolume ?? 100), 200),
    echoCancellation: cfg.echoCancellation ?? null,
    audioCodec: cfg.audioCodec || "FLAC 16kHz",
    asrMode: cfg.asrMode === "cloud" ? "cloud" : "local",
    localModel: cfg.localModel === "paraformer" ? "paraformer" : "sensevoice",
    vadSilenceMs: cfg.vadSilenceMs || 800,
    cloudProvider: cfg.cloudProvider || builtinCloudProviders[0],
    cloudEndpoint: cfg.cloudEndpoint ?? DEFAULT_CONFIG.cloudEndpoint,
    cloudApiKey: cfg.cloudApiKey ?? "",
    cloudPluginSettings: cfg.cloudPluginSettings ?? {},
  } as const satisfies AppConfig;
}

// Apply a settings snapshot atomically. Subscribers still see only their own field.
const config = signal(normalizeConfig({}));
const field = <K extends keyof ReturnType<typeof normalizeConfig>>(key: K) => computed(() => config()[key]);
export const theme = field("theme");
export const hudSize = field("hudSize");
export const hudSolid = field("hudSolid");
const hudTranslucentOpacity = field("hudTranslucentOpacity");
export const finalCaptionColor = field("finalCaptionColor");
export const pendingCaptionColor = field("pendingCaptionColor");
export const keepInBackground = field("keepInBackground");
export const autoLaunch = field("autoLaunch");
export const inputSource = field("inputSource");
export const micDevice = field("micDevice");
export const micNoiseSuppression = field("micNoiseSuppression");
export const autoGain = field("autoGain");
export const micVolume = field("micVolume");
export const systemVolume = field("systemVolume");
export const echoCancellation = field("echoCancellation");
export const audioCodec = field("audioCodec");
export const asrMode = field("asrMode");
export const localModel = field("localModel");
export const vadSilenceMs = field("vadSilenceMs");
export const cloudProvider = field("cloudProvider");
export const cloudPlugins = signal<CloudPluginDto[]>([]);
const cloudPluginSettings = field("cloudPluginSettings");
const selectedCloudPlugin = () => cloudPlugins().find((plugin) => plugin.name === cloudProvider());
export const cloudProviderSupported = () => {
  const name = cloudProvider().toLowerCase();
  return Boolean(selectedCloudPlugin()) || name.includes("funasr") || name.includes("deepgram");
};
const builtinCloudFields: CloudSettingFieldDto[] = [
  { key: "endpoint", label: "WebSocket 地址", placeholder: "wss://api.deepgram.com/v1/listen", inputType: "url", required: false },
  { key: "apiKey", label: "API Key", placeholder: "可选（FunASR 内网可留空）", inputType: "password", required: false },
];

export function cloudSettingFields() {
  return selectedCloudPlugin()?.fields ?? (cloudProviderSupported() ? builtinCloudFields : []);
}

function selectedCloudSettings() {
  const plugin = selectedCloudPlugin();
  if (!plugin) return undefined;
  const settings = cloudPluginSettings();
  return Object.prototype.hasOwnProperty.call(settings, plugin.name) ? settings[plugin.name] : {};
}

export function cloudSettingValue(key: string): string {
  const pluginSettings = selectedCloudSettings();
  if (pluginSettings) {
    return Object.prototype.hasOwnProperty.call(pluginSettings, key) ? pluginSettings[key] : "";
  }
  return key === "endpoint" ? config().cloudEndpoint : config().cloudApiKey;
}

const beginCloudTest = latestRequest();
function resetCloudTest() {
  beginCloudTest();
  cloudTestStatus.set(null);
}

export function selectCloudProvider(name: string) {
  resetCloudTest();
  void persistConfig({ cloudProvider: name });
}

export function persistCloudSetting(key: string, value: string) {
  resetCloudTest();
  const pluginSettings = selectedCloudSettings();
  if (!pluginSettings) {
    return persistConfig(key === "endpoint" ? { cloudEndpoint: value } : { cloudApiKey: value });
  }
  return persistConfig({
    cloudPluginSettings: {
      ...cloudPluginSettings(),
      [cloudProvider()]: { ...pluginSettings, [key]: value },
    },
  });
}

// Connection tests and recordings must use the same provider-specific snapshot.
export const cloudConnection = computed(() => {
  const pluginSettings = selectedCloudSettings();
  const builtin = !pluginSettings && cloudProviderSupported();
  return {
    cloudProvider: cloudProvider(),
    cloudEndpoint: builtin ? config().cloudEndpoint : undefined,
    cloudApiKey: builtin ? config().cloudApiKey : undefined,
    cloudPluginSettings: pluginSettings,
  };
});

// Shell visibility signals
export const mainWindowOpen = signal<boolean>(true);
export const hudVisible = signal<boolean>(false);
export const settingsOpen = signal<boolean>(false);
export const settingsTab = signal<SettingsTab>("general");
export const exportOpen = signal<boolean>(false);
export const exportFormat = signal<ExportFormat>("md");
export const exportPreview = signal<ExportPreviewDto>({ content: "", segmentCount: 0, charCount: 0 });
export const toastMessage = signal<string | null>(null);

// Sessions & transcript signals
export const sessions = signal<SessionSummary[]>([]);
export const activeSessionId = signal<string | null>(null);
export const segments = signal<SegmentDto[]>([]);
export const searchQuery = signal("");
// Keep the last completed search visible while a newer input is pending.
export const matchedQuery = signal("");
export const snippets = signal(new Map<string, string>());
export const onlyBookmarked = signal(false);
export const waveformBars = signal<number[]>(new Array(136).fill(0.14));

// Recording signals
export const recState = signal<RecState>("idle");
export const recSessionId = signal<string | null>(null);
export const saving = () => recState() === "saving";
export const transcribing = signal<string[]>([]);
const lastStopped = signal<string | null>(null);
export const transcriptSessionId = () => recSessionId() ?? lastStopped();
const drains = new Set<Promise<void>>();
let audioSaved: ((session: SessionSummary) => void) | null = null;
const recElapsedSeconds = signal(0);
export const recElapsedText = computed(() => formatTime(recElapsedSeconds() * 1000, false));
export const audioLevel = signal(0);
export const interimText = signal("");
let interimUtteranceId = "";
export const interimStartMs = signal(0);

// Playback signals
export const isPlaying = signal(false);
export const scrubRatio = signal<number | null>(null);
export const isScrubbing = computed(() => scrubRatio() !== null);
export const currentMs = signal(0);
export const playbackRate = signal(1.0);
export const playbackVolume = signal(1.0);
export const playbackMuted = computed(() => playbackVolume() <= 0.001);

// System & storage metadata signals
export const devices = signal<AudioDeviceDto[]>([]);
export const systemAudioStatus = signal("就绪");
export const storageStats = signal<StorageStatsDto>({
  dataDir: "", audioBytes: 0, dbBytes: 0, modelBytes: 0, totalBytes: 0, sessionCount: 0, segmentCount: 0,
});
export const localModels = signal<LocalModelDto[]>([]);
type ModelProgress = { id: string; received: number; total: number };
export const modelDownload = signal<ModelProgress | null>(null);
export const failedDownload = signal<{ id: string; message: string } | null>(null);
export const modelDownloadAvailable = typeof EchoNative.downloadLocalModel === "function";

export async function downloadLocalModel(model: LocalModelDto) {
  if (model.downloaded || modelDownload() || !modelDownloadAvailable) return;
  failedDownload.set(null);
  modelDownload.set({ id: model.id, received: 0, total: 0 });
  try {
    await EchoNative.downloadLocalModel(model.id);
    await refreshStorageAndModels();
    const selected = asrMode() === "local" && localModel() === model.id;
    showToast(model.name + " 已安装" + (recSessionId() && selected ? "，下次录音生效" : ""));
  } catch (error) {
    const message = (error as Error).message || String(error);
    failedDownload.set({ id: model.id, message });
  } finally {
    modelDownload.set(null);
  }
}

export const cloudTestStatus = signal<string | null>(null);

// Live audio input test signals
type TestMeter = {
  level: number;
  db: number;
  hasSignal: boolean;
  elapsedMs: number;
  warningBadge?: string | null;
  warningMessage?: string | null;
};
const quiet: TestMeter = { level: 0, db: -96, hasSignal: false, elapsedMs: 0 };
export const audioTestMeter = signal(quiet);
export const audioTestActive = signal(false);
export const audioTestInfo = signal<AudioTestStatusDto | null>(null);
export const audioTestError = signal<string | null>(null);

// Derived theme helpers
export const colors = computed(() => palette(theme()));
export const hudBackgroundOpacity = computed(() =>
  hudSolid() ? 100 : hudTranslucentOpacity() ?? colors().hudDefaultOpacity,
);
export const hudBackgroundColor = computed(() =>
  hudSolid() ? colors().hudBgSolid : `rgba(${colors().hudBgRgb}, ${hudBackgroundOpacity() / 100})`,
);

export const effectiveFinalColor = computed(
  () => finalCaptionColor() ?? (theme() === "light" ? "#111111" : "#ededed"),
);

export const effectivePendingColor = computed(
  () => pendingCaptionColor() ?? (theme() === "light" ? "#0284c7" : "#60a5fa"),
);

export const activeSession = computed<SessionSummary | null>(() => {
  const id = activeSessionId();
  const list = sessions();
  if (!list.length) return null;
  return list.find((s) => s.id === id) ?? list[0];
});

const lookup = computed(() => segmentLookup(segments()));
export const currentPlayingSegmentId = computed(() => lookup()(currentMs()));

let toastTimer: ReturnType<typeof setTimeout> | undefined;
export function showToast(msg: string) {
  toastMessage.set(msg);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toastMessage.set(null), 2200);
}

async function tryToast(label: string, run: () => Promise<void>) {
  try {
    await run();
  } catch (err) {
    showToast(`${label}: ${(err as Error).message}`);
  }
}

export function formatTime(ms: number, includeHours = true): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(totalSec / 3600);
  const mm = String(Math.floor((totalSec % 3600) / 60)).padStart(2, "0");
  const ss = String(totalSec % 60).padStart(2, "0");
  return !includeHours && h === 0 ? `${mm}:${ss}` : `${String(h).padStart(2, "0")}:${mm}:${ss}`;
}

export function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let idx = 0, val = bytes;
  while (val >= 1024 && idx < 3) { val /= 1024; idx++; }
  return idx === 0 ? `${val} B` : `${val.toFixed(1)} ${units[idx]}`;
}

function clockTime(d: Date) {
  return [d.getHours(), d.getMinutes()].map(n => String(n).padStart(2, "0")).join(":");
}

export function formatDateGroup(startedAtMs: number, now = new Date()): "今天" | "昨天" | "更早" {
  // Local days can contain more or less than 24 hours.
  const midnight = (daysAgo: number) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() - daysAgo).getTime();
  return startedAtMs >= midnight(0) ? "今天" : startedAtMs >= midnight(1) ? "昨天" : "更早";
}

export function formatDateLabel(startedAtMs: number): string {
  const date = new Date(startedAtMs);
  const group = formatDateGroup(startedAtMs);
  const day = group === "更早" ? `${date.getMonth() + 1}月${date.getDate()}日` : group;
  return `${day} ${clockTime(date)}`;
}

const beginSave = latestRequest();
let pendingConfigSave = Promise.resolve();
// Serialize the initial OS read with clicks and drain both before quitting.
const enqueueLogin = commandQueue();

export async function persistConfig(patch?: Partial<AppConfig>) {
  const snapshot = patch ? normalizeConfig({ ...config(), ...patch }) : config();
  if (snapshot.theme !== theme()) setColorScheme(snapshot.theme);
  config.set(snapshot);
  const latest = beginSave();
  pendingConfigSave = pendingConfigSave
    .then(() => latest() ? EchoNative.saveConfig(snapshot) : undefined)
    .catch((err) => {
      console.warn("failed to persist config:", err);
      showToast("设置保存失败");
    });
  await pendingConfigSave;
}

const beginModelScan = latestRequest();

export async function refreshLocalModels() {
  const latest = beginModelScan();
  const models = await EchoNative.listLocalModels();
  if (latest()) localModels.set(models);
}

export async function refreshStorageAndModels() {
  await Promise.all([
    EchoNative.getStorageStats().then((stats) => storageStats.set(stats)),
    refreshLocalModels(),
  ]).catch((e) => console.warn("failed to refresh storage/models:", e));
}

const beginSearch = latestRequest();
let sessionRevision = 0;
const beginSelection = latestRequest();
const edits = new TranscriptEdits();
// A history query may observe an insert before its final notification or
// return an older snapshot afterwards, even when another session is open.
const liveIds = new Set<number>();
const finalizedUtterances = new Set<string>();
let openingTranscripts: (() => void)[] | null = null;
let liveDuration = 0;

function resetTranscript() {
  liveIds.clear();
  finalizedUtterances.clear();
  liveDuration = 0;
  interimText.set("");
  interimUtteranceId = "";
}

function withProgress(s: SessionSummary): SessionSummary {
  if (s.id !== recSessionId()) return s;
  return {
    ...s,
    segmentCount: Math.max(s.segmentCount, liveIds.size),
    durationMs: Math.max(s.durationMs, liveDuration),
  };
}

let playbackRequest = 0;
const beginPreview = latestRequest();
const enqueueSearch = commandQueue();
let pendingPlayback = Promise.resolve();

function updateSession(id: string, update: (s: SessionSummary) => SessionSummary) {
  sessions.update((list) => list.map((s) => s.id === id ? update(s) : s));
}

export async function loadSessions(query = searchQuery()) {
  const latest = beginSearch();
  const q = query.trim();
  // Publish the results and their query together. Only the SQLite search
  // is serialized, so a slow waveform cannot delay the next search.
  let selection: Promise<void> | undefined;
  await enqueueSearch(async () => {
    while (latest()) {
      const revision = sessionRevision;
      const { sessions: list, hits } = q
        ? await EchoNative.searchArchive(q)
        : { sessions: await EchoNative.listSessions(null, 200, 0), hits: [] };
      // A stop or rename may have committed while this read was in flight.
      if (revision !== sessionRevision) continue;
      if (!latest()) return;
      sessions.set(recSessionId() ? list.map(withProgress) : list);
      const first = new Map<string, string>();
      for (const { sessionId, text } of hits) {
        if (!first.has(sessionId)) first.set(sessionId, text);
      }
      snippets.set(first);
      if (!list.some(s => s.id === activeSessionId())) {
        selection = selectSession(list[0]?.id ?? null);
      }
      matchedQuery.set(q);
      return;
    }
  });
  await selection;
}

function resetSelection(id: string | null) {
  playbackRequest++;
  if (!recSessionId()) edits.clear();
  scrubRatio.set(null);
  activeSessionId.set(id);
  isPlaying.set(false);
  currentMs.set(0);
  segments.set([]);
  waveformBars.set(new Array(136).fill(0.12));
}

export async function selectSession(id: string | null) {
  const latest = beginSelection();
  if (id !== activeSessionId()) {
    if (activeSessionId()) pausePlayback();
    resetSelection(id);
  }
  if (!id) return;
  const before = segments();
  const cursor = currentMs();
  await Promise.all([
    EchoNative.getSessionSegments(id).then((snapshot) => {
      if (!latest()) return;
      const rows = edits.merge(snapshot, before, segments());
      segments.set(rows);
      if (id === recSessionId()) {
        for (const row of rows) liveIds.add(row.id);
        updateSession(id, withProgress);
      }
      if (!isPlaying() && !isScrubbing() && currentMs() === cursor) {
        currentMs.set(rows[0]?.startMs ?? 0);
      }
    }),
    EchoNative.getWaveform(id, 136).then((bars) => {
      if (latest()) waveformBars.set(bars.length ? bars : new Array(136).fill(0.12));
    }),
  ]);
}

export function updateSearchQuery(value: string) {
  searchQuery.set(value);
  void loadSessions(value).catch((error) => console.warn("Failed to search", error));
}

const enqueueRecording = commandQueue();
let quitting = false;

function recordingCommand(message: string, run: () => Promise<void>) {
  return enqueueRecording(run).catch((err) => showToast(message + "：" + (err as Error).message));
}

export function startRecording(simulateInput = false) {
  if (quitting) return Promise.resolve();
  return recordingCommand("无法开始录音", async () => {
    if (recState() !== "idle") return;
    if (asrMode() === "cloud" && !cloudProviderSupported()) {
      showToast("此版本不支持所选的云端转写服务");
      return;
    }
    playbackRequest++;
    await Promise.all([stopAudioTest(), pendingPlayback, pendingConfigSave]);
    const pending: (() => void)[] = [];
    openingTranscripts = pending;
    let created: SessionSummary;
    try {
      created = await EchoNative.startSession({
        title: `实时录音 ${clockTime(new Date())}`,
        sourceType: inputSource(),
        micDevice: micDevice(),
        micNoiseSuppression: micNoiseSuppression(),
        codec: audioCodec(),
        asrMode: asrMode(),
        localModel: localModel(),
        vadSilenceMs: vadSilenceMs(),
        ...cloudConnection(),
        simulateInput,
      });
    } finally {
      openingTranscripts = null;
    }
    sessions.update((prev) => [created, ...prev.filter((s) => s.id !== created.id)]);
    beginSelection();
    resetSelection(created.id);
    // A history filter can hide every new final segment. Keep the previous
    // view intact until startSession succeeds, then invalidate any old read.
    onlyBookmarked.set(false);
    if (searchQuery() || matchedQuery()) {
      matchedQuery.set("");
      snippets.set(new Map());
      updateSearchQuery("");
    } else beginSearch();
    resetTranscript();
    recElapsedSeconds.set(0);
    lastStopped.set(null);
    recSessionId.set(created.id);
    recState.set("recording");
    for (const deliver of pending) deliver();
    hudVisible.set(true);
    showToast("已开始录音");
  });
}

async function finishTranscript(sid: string, completion: Promise<SessionSummary>) {
  try {
    const final = await completion;
    sessionRevision++;
    updateSession(sid, old => ({ ...old, segmentCount: final.segmentCount, bookmarkCount: final.bookmarkCount }));
    if (activeSessionId() === sid) await selectSession(sid);
  } catch (error) {
    showToast("录音已保存，转写收尾失败：" + (error as Error).message);
  } finally {
    transcribing.update(ids => ids.filter(id => id !== sid));
    if (lastStopped() === sid) {
      lastStopped.set(null);
      resetTranscript();
    }
  }
}

export function stopRecording() {
  return recordingCommand("停止录音失败", async () => {
    const sid = recSessionId();
    if (!sid) return;
    recState.set("saving");
    audioLevel.set(0);

    // Release the command queue when audio is safe. The original native
    // promise still owns the cloud connection until its final words arrive.
    const ready = new Promise<{ session: SessionSummary; pending: boolean }>(resolve => {
      audioSaved = session => { if (session.id === sid) resolve({ session, pending: true }); };
    });
    try {
      const completion = EchoNative.stopSession(sid);
      const { session: saved, pending } = await Promise.race([
        ready, completion.then(session => ({ session, pending: false })),
      ]);
      sessionRevision++;
      updateSession(sid, () => saved);
      showToast("已停止并保存");
      if (pending) {
        lastStopped.set(sid);
        transcribing.update(ids => [...ids, sid]);
        const drain = finishTranscript(sid, completion).finally(() => drains.delete(drain));
        drains.add(drain);
      }
    } finally {
      recState.set("idle");
      recSessionId.set(null);
      audioSaved = null;
      if (!lastStopped()) resetTranscript();
    }
    await Promise.all([activeSessionId() === sid && selectSession(sid), refreshStorageAndModels()]);
  });
}

export async function finishRecordingAndSettings() {
  await Promise.all([stopAudioTest(), stopRecording(), enqueueLogin(() => pendingConfigSave)]);
  await Promise.all([...drains]);
}

// NSH gives quit listeners only 200 ms. Handle user requests before that
// deadline starts so a slow provider can still deliver its last sentence.
export function requestQuit() {
  if (quitting) return;
  quitting = true;
  void finishRecordingAndSettings().then(() => Application.quit()).catch(error => {
    quitting = false;
    Application.cancelQuitRequest();
    showToast("退出前保存失败：" + String(error));
  });
}

export function togglePauseRecording() {
  return recordingCommand("操作失败", async () => {
    const sid = recSessionId();
    if (!sid) return;
    if (recState() === "recording") {
      await EchoNative.pauseSession(sid);
      recState.set("paused");
      audioLevel.set(0);
      showToast("已暂停");
    } else if (recState() === "paused") {
      await EchoNative.resumeSession(sid);
      recState.set("recording");
      showToast("继续录音");
    }
  });
}

// Keep SQLite commits and their UI acknowledgments in the same order.
const enqueueEdit = commandQueue();
function editSegment(run: () => Promise<[id: number, bookmark: boolean | null] | null>) {
  return enqueueEdit(async () => {
    const result = await run();
    if (!result) return;
    const [id, mark] = result;
    if (mark === null) liveIds.delete(id);
    segments.update((list) => edits.set(list, id, mark));
    await Promise.all([loadSessions(), mark === null && refreshStorageAndModels()]);
    showToast(mark === null ? "已删除录音片段" : mark ? "已打书签" : "已取消书签");
  }).catch((err) => showToast("字幕操作失败：" + (err as Error).message));
}

export function toggleSegmentBookmark(id: number) {
  return editSegment(async () => [id, await EchoNative.toggleBookmark(id)]);
}

export function deleteSegmentById(id: number) {
  return editSegment(async () => await EchoNative.deleteSegment(id) ? [id, null] : null);
}

export function bookmarkLatest() {
  const target = recSessionId() ?? activeSessionId();
  return editSegment(async () => {
    const id = target && await EchoNative.bookmarkLatest(target);
    if (id) return [id, true];
    showToast("暂无可标记字幕");
    return null;
  });
}

export async function renameActiveSession(newTitle: string) {
  const sess = activeSession();
  const trimmed = newTitle.trim();
  if (!sess || !trimmed || trimmed === sess.title) return;
  const ok = await EchoNative.renameSession(sess.id, trimmed);
  if (ok) {
    sessionRevision++;
    updateSession(sess.id, (s) => ({ ...s, title: trimmed }));
    showToast("已重命名会话");
  }
}

export function deleteSessionById(sessionId: string) {
  return tryToast("删除会话失败", async () => {
    if (!await EchoNative.deleteSession(sessionId)) return;
    await Promise.all([loadSessions(), refreshStorageAndModels()]);
    showToast("已删除会话");
  });
}

export async function seekAndPlay(ms: number) {
  const sess = activeSession();
  if (!sess) return;
  const request = ++playbackRequest;
  const clamped = clamp(Math.round(ms), sess.durationMs);
  currentMs.set(clamped);
  // Serialize native commands too. Ignoring just the return value cannot undo
  // a late native play request that replaced a more recent one.
  pendingPlayback = pendingPlayback.then(async () => {
    if (request !== playbackRequest) return;
    isPlaying.set(clamped < sess.durationMs);
    try {
      await EchoNative.playSegment(sess.id, clamped, playbackRate(), request);
    } catch (err) {
      if (request === playbackRequest) {
        isPlaying.set(false);
        showToast(`播放失败: ${(err as Error).message}`);
      }
    }
  });
  await pendingPlayback;
}

function pausePlayback() {
  playbackRequest++;
  isPlaying.set(false);
  pendingPlayback = pendingPlayback.then(() => EchoNative.pausePlayback()).catch(() => {});
  return pendingPlayback;
}

export async function togglePlayPause() {
  const sess = activeSession();
  if (!sess) return;
  if (isPlaying()) return pausePlayback();
  const dur = sess.durationMs;
  const pos = currentMs() >= dur ? 0 : currentMs();
  await seekAndPlay(pos);
}

export async function skipBy(deltaMs: number) {
  const sess = activeSession();
  if (!sess) return;
  const dur = sess.durationMs;
  const next = clamp(currentMs() + deltaMs, dur);
  currentMs.set(next);
  if (isPlaying() && activeSessionId() === sess.id) await seekAndPlay(next);
}

let lastNonZeroVolume = 1.0;

export async function cyclePlaybackRate() {
  const speeds = [0.75, 1.0, 1.25, 1.5, 2.0];
  const idx = speeds.indexOf(playbackRate());
  const next = speeds[(idx + 1) % speeds.length];
  playbackRate.set(next);
  await EchoNative.setPlaybackRate(next);
}

export async function setPlaybackVolume(volume: number) {
  const clamped = clamp(volume);
  playbackVolume.set(clamped);
  if (clamped > 0.001) lastNonZeroVolume = clamped;
  await EchoNative.setPlaybackVolume(clamped);
}

export function togglePlaybackMute() {
  return setPlaybackVolume(playbackMuted() ? lastNonZeroVolume : 0);
}

export async function toggleTheme() {
  const next = theme() === "dark" ? "light" : "dark";
  await persistConfig({ theme: next });
}

export async function cycleHudSize() {
  const sizes: HudSize[] = ["sm", "md", "lg"];
  const labels: Record<HudSize, string> = { sm: "S", md: "M", lg: "L" };
  const idx = sizes.indexOf(hudSize());
  const next = sizes[(idx + 1) % sizes.length];
  await persistConfig({ hudSize: next });
  showToast(`字号 ${labels[next]}`);
}

export function setHudBackgroundOpacity(opacity: number) {
  const value = opacityPercent(opacity);
  config.update((cfg) => ({
    ...cfg,
    hudSolid: value === 100,
    hudTranslucentOpacity: value < 100 ? value : cfg.hudTranslucentOpacity,
  }));
}

export async function toggleInputSource() {
  const next = inputSource() === "mic" ? "mixed" : "mic";
  await persistConfig({ inputSource: next });
  showToast(next === "mixed" ? "音源：系统 + 麦克风" : "音源：麦克风");
}

export const toggleAutoLaunch = () => enqueueLogin(async () => {
  const next = !autoLaunch();
  if (isDesktopAvailable) {
    try {
      await Application.setLaunchAtLogin(next);
      const actual = await Application.launchAtLogin();
      await persistConfig({ autoLaunch: actual });
      showToast(actual ? "已开启登录自启" : "已关闭登录自启");
      return;
    } catch {
      // Under `nsh run` (bare binary), launchAtLogin may not be supported; persist preference cleanly.
    }
  }
  await persistConfig({ autoLaunch: next });
  showToast(next ? "已记录登录自启偏好" : "已关闭登录自启");
});

export async function openExportModal(format?: ExportFormat) {
  const sess = activeSession();
  if (!sess) return;
  if (format) exportFormat.set(format);
  exportOpen.set(true);
  await refreshExportPreview();
}

export function refreshExportPreview() {
  const sess = activeSession();
  if (!sess) return Promise.resolve();
  return tryToast("生成导出预览失败", async () => {
    const latest = beginPreview();
    const preview = await EchoNative.previewExport(sess.id, exportFormat());
    if (latest() && activeSessionId() === sess.id) exportPreview.set(preview);
  });
}

export function copyExportContent() {
  const text = exportPreview().content;
  if (!text) return Promise.resolve();
  return tryToast("复制失败", async () => {
    await Clipboard.writeText(text);
    showToast("已复制");
  });
}

export function saveExportWithDialog() {
  const sess = activeSession();
  if (!sess) return Promise.resolve();
  return tryToast("导出失败", async () => {
    const savedPath = await EchoNative.exportSessionDialog(sess.id, exportFormat());
    if (savedPath) {
      showToast(`已导出 .${exportFormat()}`);
      exportOpen.set(false);
    }
  });
}

export function rebuildFts() {
  return tryToast("重建索引失败", async () => {
    await EchoNative.rebuildFtsIndex();
    showToast("已重建 FTS5 trigram 全文索引");
  });
}

export function openDataFolder() {
  return tryToast("打开目录失败", () => EchoNative.openDataDir());
}

const enqueueTest = commandQueue();
const beginTest = latestRequest();
let closingTest = Promise.resolve();

export function startAudioTest(target = micDevice()) {
  if (quitting) return Promise.resolve();
  const current = beginTest();
  audioTestError.set(null);
  audioTestMeter.set(quiet);
  audioTestInfo.set(null);
  audioTestActive.set(true);
  return enqueueTest(async () => {
    if (!current()) return;
    try {
      const info = await EchoNative.startAudioTest(target);
      if (!current()) return;
      audioTestInfo.set(info);
      audioTestMeter.set({ ...quiet, warningBadge: info.warningBadge, warningMessage: info.warningMessage });
    } catch (err) {
      if (!current()) return;
      const msg = (err as Error).message || String(err);
      audioTestActive.set(false);
      audioTestError.set(msg);
      showToast(msg);
    }
  });
}

export function stopAudioTest() {
  if (!audioTestActive()) return closingTest;
  // Invalidate a pending permission prompt, then release the input after it settles.
  beginTest();
  audioTestActive.set(false);
  audioTestInfo.set(null);
  audioTestMeter.set(quiet);
  closingTest = enqueueTest(() => EchoNative.stopAudioTest()).catch(err => showToast(String(err)));
  return closingTest;
}

export async function testCloudAsr() {
  if (!cloudProviderSupported()) return;
  const latest = beginCloudTest();
  const { cloudProvider, cloudEndpoint, cloudApiKey, cloudPluginSettings } = cloudConnection();
  cloudTestStatus.set("正在连接...");
  const message = await EchoNative.testCloudConnection(
    cloudProvider, cloudEndpoint ?? "", cloudApiKey ?? "", undefined, cloudPluginSettings,
  )
    .then((result) => result.message, (err) => "测试失败 " + (err as Error).message);
  if (latest()) {
    cloudTestStatus.set(message);
    showToast(message);
  }
}

let initialized = false;
const unsubs: (() => void)[] = [];

async function registerListeners() {
  async function on<T>(topic: string, listener: (event: T) => void) {
    const off = await EchoNative.on(topic, (raw) => {
      try {
        const event = JSON.parse(raw);
        // Native capture starts before startSession returns its session ID.
        if (openingTranscripts && topic.startsWith("transcript_")) {
          openingTranscripts.push(() => listener(event));
        } else listener(event);
      } catch (error) {
        console.warn("Invalid Echo event", topic, error);
      }
    });
    if (initialized) unsubs.push(off);
    else off();
  }
  await Promise.all([
    on<{ sessionId: string; level: number; elapsedMs: number }>("audio_level", (ev) => {
      const sid = recSessionId();
      if (!sid || sid !== ev.sessionId || recState() !== "recording") return;

      audioLevel.set(ev.level);
      const elapsedSeconds = nextSecond(recElapsedSeconds(), ev.elapsedMs);
      if (elapsedSeconds === recElapsedSeconds()) return;
      recElapsedSeconds.set(elapsedSeconds);
      liveDuration = Math.max(liveDuration, ev.elapsedMs);
      updateSession(sid, withProgress);
    }),
    on<{ utteranceId: string; sessionId: string; text: string; startMs: number }>("transcript_interim", (ev) => {
      if (ev.sessionId === transcriptSessionId() && !finalizedUtterances.has(ev.utteranceId)) {
        interimUtteranceId = ev.utteranceId;
        interimText.set(ev.text);
        interimStartMs.set(ev.startMs);
      }
    }),
    on<{ utteranceId: string; segment: SegmentDto }>("transcript_final", (ev) => {
      if (ev.segment.sessionId !== transcriptSessionId()) return;
      // A final can overtake its interim on a different subscription.
      finalizedUtterances.add(ev.utteranceId);
      if (ev.utteranceId === interimUtteranceId) {
        interimText.set("");
        interimUtteranceId = "";
      }
      const seg = edits.apply(ev.segment);
      if (!seg) return;
      if (activeSessionId() === seg.sessionId) segments.update(list => appendFinal(list, seg, liveIds));
      else liveIds.add(seg.id);
      liveDuration = Math.max(liveDuration, seg.endMs);
      updateSession(seg.sessionId, withProgress);
    }),
    on<{ sessionId: string; state: string; message?: string | null; session?: SessionSummary }>("session_state", (ev) => {
      if (ev.state === "audio_saved" && ev.session?.id === ev.sessionId) audioSaved?.(ev.session);
      if ((ev.state === "error" || ev.state === "warning") && ev.message) {
        showToast(ev.message);
      }
    }),
    on<ModelProgress>("model_download_progress", (ev) => {
      if (modelDownload()?.id === ev.id) modelDownload.set(ev);
    }),
    on<TestMeter>("audio_test_level", (ev) => {
      if (!audioTestInfo()) return;
      audioTestMeter.set(ev.hasSignal || audioTestMeter().hasSignal
        ? { ...ev, hasSignal: true, warningBadge: null, warningMessage: null }
        : ev);
    }),
    on<{ requestId: number; sessionId: string; currentMs: number; isPlaying: boolean }>("playback_progress", (ev) => {
      if (ev.requestId !== playbackRequest) return;
      if (!acceptsProgress(activeSessionId(), ev.sessionId, isScrubbing())) return;
      currentMs.set(ev.currentMs);
      isPlaying.set(ev.isPlaying);
    }),
  ]);
}

export async function initApp(): Promise<void> {
  if (initialized) return;
  initialized = true;

  try {
    const [init] = await Promise.all([
      EchoNative.init().then((res) => {
        config.set(normalizeConfig(res.config));
        setColorScheme(theme());
        devices.set(res.devices);
        systemAudioStatus.set(res.systemAudioStatus);
        cloudPlugins.set(res.cloudPlugins ?? []);
        storageStats.set(res.storage);
        if (isDesktopAvailable) {
          void enqueueLogin(async () => {
            const actual = await Application.launchAtLogin();
            if (actual !== autoLaunch()) config.update((cfg) => ({ ...cfg, autoLaunch: actual }));
          }).catch(() => {});
        }
        return res;
      }),
      registerListeners(),
      loadSessions(""),
      refreshLocalModels(),
    ]);
    if (init.recoveredSessions.length > 0) {
      showToast(`已恢复 ${init.recoveredSessions.length} 个未封口录音会话`);
    }
  } catch (err) {
    console.error("Echo init error:", err);
    showToast(`无法初始化 Echo：${(err as Error).message}`);
  }
}

export function disposeAppListeners() {
  beginSearch();
  beginSelection();
  playbackRequest++;
  while (unsubs.length > 0) {
    const fn = unsubs.pop();
    try {
      fn?.();
    } catch { /* Keep detaching the other listeners if one unsubscribe fails. */ }
  }
  initialized = false;
}
