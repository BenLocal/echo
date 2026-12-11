import { Clipboard, computed, setColorScheme, signal } from "nsh";
import { Application, isAvailable as isDesktopAvailable } from "nsh/desktop";
import {
  EchoNative,
  type AppConfig,
  type AudioDeviceDto,
  type AudioTestStatusDto,
  type ExportPreviewDto,
  type LocalModelDto,
  type SearchHitDto,
  type SegmentDto,
  type SessionSummary,
  type StorageStatsDto,
} from "echo-native";
import { palette } from "./theme";

export type SettingsTab = "general" | "audio" | "asr" | "storage";
export type RecState = "idle" | "recording" | "paused";
export type HudSize = "sm" | "md" | "lg";
export type ExportFormat = "md" | "srt" | "txt";

// Configuration signals
export const theme = signal<"dark" | "light">("dark");
export const hudSize = signal<HudSize>("md");
export const hudSolid = signal<boolean>(false);
const hudTranslucentOpacity = signal<number | null>(null);
export const finalCaptionColor = signal<string | null>(null);
export const pendingCaptionColor = signal<string | null>(null);
export const keepInBackground = signal<boolean>(true);
export const autoLaunch = signal<boolean>(false);
export const inputSource = signal<"mic" | "mixed">("mic");
export const micDevice = signal<string>("default");
export const micNoiseSuppression = signal(false);
export const echoCancellation = signal<boolean | null>(null);
export const audioCodec = signal<string>("FLAC 16kHz");
export const asrMode = signal<"local" | "cloud">("local");
export const localModel = signal<"sensevoice" | "paraformer">("sensevoice");
export const vadSilenceMs = signal<number>(800);
export const builtinCloudProviders = ["FunASR WS", "Deepgram WS"] as const;
export const cloudProvider = signal<string>(builtinCloudProviders[0]);
export const cloudEndpoint = signal<string>("wss://dashscope.aliyuncs.com/api-ws/v1/inference");
export const cloudApiKey = signal<string>("");
export const optionalCloudProvider = signal<string | null>(null);
export const usesOptionalCloudProvider = () => cloudProvider() === optionalCloudProvider();
export const cloudProviderSupported = () => {
  const name = cloudProvider().toLowerCase();
  return usesOptionalCloudProvider() || name.includes("funasr") || name.includes("deepgram");
};
export const iflytekEndpoint = signal("");
export const iflytekApiKey = signal("");
export const iflytekApiSecret = signal("");

// Shell visibility signals
export const mainWindowOpen = signal<boolean>(true);
export const hudVisible = signal<boolean>(false);
export const settingsOpen = signal<boolean>(false);
export const settingsTab = signal<SettingsTab>("general");
export const exportOpen = signal<boolean>(false);
export const exportFormat = signal<ExportFormat>("md");
export const exportPreview = signal<ExportPreviewDto>({
  content: "",
  segmentCount: 0,
  charCount: 0,
});
export const toastMessage = signal<string | null>(null);

// Sessions & transcript signals
export const sessions = signal<SessionSummary[]>([]);
export const activeSessionId = signal<string | null>(null);
export const segments = signal<SegmentDto[]>([]);
export const searchQuery = signal<string>("");
export const searchHits = signal<SearchHitDto[]>([]);
export const onlyBookmarked = signal<boolean>(false);
export const waveformBars = signal<number[]>(new Array(136).fill(0.14));

// Recording signals
export const recState = signal<RecState>("idle");
export const recSessionId = signal<string | null>(null);
const recElapsedSeconds = signal(0);
export const recElapsedText = computed(() => formatTime(recElapsedSeconds() * 1000, false));
export const audioLevel = signal<number>(0);
export const interimText = signal<string>("");
export const interimUtteranceId = signal<string>("");
export const interimStartMs = signal<number>(0);

// Playback signals
export const isPlaying = signal<boolean>(false);
export const isScrubbing = signal<boolean>(false);
export const playbackSessionId = signal<string | null>(null);
export const currentMs = signal<number>(0);
export const playbackRate = signal<number>(1.0);
export const playbackVolume = signal<number>(1.0);
export const playbackMuted = signal<boolean>(false);

// System & storage metadata signals
export const devices = signal<AudioDeviceDto[]>([]);
export const systemAudioStatus = signal<string>("就绪");
export const storageStats = signal<StorageStatsDto>({
  dataDir: "",
  audioBytes: 0,
  dbBytes: 0,
  modelBytes: 0,
  totalBytes: 0,
  sessionCount: 0,
  segmentCount: 0,
});
export const localModels = signal<LocalModelDto[]>([]);
export const cloudTestStatus = signal<string | null>(null);
export const appReady = signal<boolean>(false);

// Live audio input test signals
export const audioTestActive = signal<boolean>(false);
export const audioTestLevel = signal<number>(0);
export const audioTestPeak = signal<number>(0);
export const audioTestDb = signal<number>(-96);
export const audioTestHasSignal = signal<boolean>(false);
export const audioTestElapsedMs = signal<number>(0);
export const audioTestInfo = signal<AudioTestStatusDto | null>(null);
export const audioTestError = signal<string | null>(null);
export const audioTestWarningBadge = signal<string | null>(null);
export const audioTestWarningMessage = signal<string | null>(null);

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

export const recordingSession = computed<SessionSummary | null>(() => {
  const id = recSessionId();
  if (!id) return null;
  return sessions().find((s) => s.id === id) ?? null;
});

export const currentPlayingSegmentId = computed<number | null>(() => {
  const ms = currentMs();
  const list = segments();
  for (let i = 0; i < list.length; i++) {
    const seg = list[i];
    if (ms >= seg.startMs && ms <= seg.endMs) {
      return seg.id;
    }
  }
  return null;
});

let toastTimer: ReturnType<typeof setTimeout> | undefined;
export function showToast(msg: string) {
  toastMessage.set(msg);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    toastMessage.set(null);
  }, 2200);
}

export function formatTime(ms: number, includeHours = true): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  if (!includeHours && h === 0) return `${mm}:${ss}`;
  return `${String(h).padStart(2, "0")}:${mm}:${ss}`;
}

export function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let idx = 0;
  let val = bytes;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return idx === 0 ? `${val} B` : `${val.toFixed(1)} ${units[idx]}`;
}

export function formatDateGroup(startedAtMs: number): "今天" | "昨天" | "更早" {
  const d = new Date(startedAtMs);
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfYesterday = startOfToday - 86_400_000;
  if (d.getTime() >= startOfToday) return "今天";
  if (d.getTime() >= startOfYesterday) return "昨天";
  return "更早";
}

export function formatDateLabel(startedAtMs: number): string {
  const d = new Date(startedAtMs);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const group = formatDateGroup(startedAtMs);
  if (group === "今天") return `今天 ${hh}:${mm}`;
  if (group === "昨天") return `昨天 ${hh}:${mm}`;
  return `${d.getMonth() + 1}月${d.getDate()}日 ${hh}:${mm}`;
}

function applyConfigToSignals(cfg: AppConfig) {
  const nextTheme = cfg.theme === "light" ? "light" : "dark";
  theme.set(nextTheme);
  setColorScheme(nextTheme);
  hudSize.set(cfg.hudSize === "sm" || cfg.hudSize === "lg" ? cfg.hudSize : "md");
  hudSolid.set(Boolean(cfg.hudSolid));
  hudTranslucentOpacity.set(
    cfg.hudTranslucentOpacity == null ? null : Math.min(cfg.hudTranslucentOpacity, 99),
  );
  finalCaptionColor.set(cfg.finalCaptionColor ?? null);
  pendingCaptionColor.set(cfg.pendingCaptionColor ?? null);
  keepInBackground.set(cfg.keepInBackground);
  autoLaunch.set(cfg.autoLaunch);
  inputSource.set(cfg.inputSource === "mixed" ? "mixed" : "mic");
  micDevice.set(cfg.micDevice || "default");
  micNoiseSuppression.set(cfg.micNoiseSuppression);
  echoCancellation.set(cfg.echoCancellation ?? null);
  audioCodec.set(cfg.audioCodec || "FLAC 16kHz");
  asrMode.set(cfg.asrMode === "cloud" ? "cloud" : "local");
  localModel.set(cfg.localModel === "paraformer" ? "paraformer" : "sensevoice");
  vadSilenceMs.set(cfg.vadSilenceMs || 800);
  cloudProvider.set(cfg.cloudProvider || "FunASR WS");
  cloudEndpoint.set(
    cfg.cloudEndpoint || "wss://dashscope.aliyuncs.com/api-ws/v1/inference",
  );
  cloudApiKey.set(cfg.cloudApiKey || "");
  iflytekEndpoint.set(cfg.iflytekEndpoint ?? "");
  iflytekApiKey.set(cfg.iflytekApiKey ?? "");
  iflytekApiSecret.set(cfg.iflytekApiSecret ?? "");
}

function currentConfigSnapshot(): AppConfig {
  return {
    theme: theme(),
    hudSize: hudSize(),
    hudSolid: hudSolid(),
    hudTranslucentOpacity: hudTranslucentOpacity(),
    finalCaptionColor: finalCaptionColor(),
    pendingCaptionColor: pendingCaptionColor(),
    keepInBackground: keepInBackground(),
    autoLaunch: autoLaunch(),
    inputSource: inputSource(),
    micDevice: micDevice(),
    micNoiseSuppression: micNoiseSuppression(),
    echoCancellation: echoCancellation(),
    audioCodec: audioCodec(),
    asrMode: asrMode(),
    localModel: localModel(),
    vadSilenceMs: vadSilenceMs(),
    cloudProvider: cloudProvider(),
    cloudEndpoint: cloudEndpoint(),
    cloudApiKey: cloudApiKey(),
    iflytekEndpoint: iflytekEndpoint(),
    iflytekApiKey: iflytekApiKey(),
    iflytekApiSecret: iflytekApiSecret(),
  };
}

let pendingConfigSave = Promise.resolve();

export async function persistConfig(patch?: Partial<AppConfig>) {
  if (patch) {
    applyConfigToSignals({ ...currentConfigSnapshot(), ...patch });
  }
  const snapshot = currentConfigSnapshot();
  pendingConfigSave = pendingConfigSave
    .then(() => EchoNative.saveConfig(snapshot))
    .catch((err) => {
      console.warn("failed to persist config:", err);
      showToast("设置保存失败");
    });
  await pendingConfigSave;
}

export async function refreshStorageAndModels() {
  try {
    const [stats, models] = await Promise.all([
      EchoNative.getStorageStats(),
      EchoNative.listLocalModels(),
    ]);
    storageStats.set(stats);
    localModels.set(models);
  } catch (e) {
    console.warn("failed to refresh storage/models:", e);
  }
}

export async function loadSessions(query?: string) {
  const q = query !== undefined ? query : searchQuery();
  const list = await EchoNative.listSessions(q.trim() ? q.trim() : null, 200, 0);
  sessions.set(list);
  if (q.trim()) {
    const hits = await EchoNative.searchSegments(q.trim(), null);
    searchHits.set(hits);
  } else {
    searchHits.set([]);
  }
  const curId = activeSessionId();
  if (!curId || !list.some((s) => s.id === curId)) {
    if (list.length > 0) {
      await selectSession(list[0].id);
    } else {
      activeSessionId.set(null);
      segments.set([]);
      waveformBars.set(new Array(136).fill(0.12));
    }
  }
}

export async function selectSession(sessionId: string) {
  if (!sessionId) return;
  activeSessionId.set(sessionId);
  if (playbackSessionId() !== sessionId && isPlaying()) {
    await EchoNative.pausePlayback().catch(() => {});
    isPlaying.set(false);
  }
  playbackSessionId.set(sessionId);
  const [segs, bars] = await Promise.all([
    EchoNative.getSessionSegments(sessionId),
    EchoNative.getWaveform(sessionId, 136),
  ]);
  segments.set(segs);
  waveformBars.set(bars.length ? bars : new Array(136).fill(0.12));
  currentMs.set(segs.length > 0 ? segs[0].startMs : 0);
}

let searchTimer: ReturnType<typeof setTimeout> | undefined;
export function updateSearchQuery(value: string) {
  searchQuery.set(value);
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    void loadSessions(value);
  }, 120);
}

export async function startRecording(simulateInput = false) {
  if (recState() !== "idle") return;
  if (asrMode() === "cloud" && !cloudProviderSupported()) {
    showToast("此版本不支持所选的云端转写服务");
    return;
  }
  if (audioTestActive()) {
    await stopAudioTest();
  }
  try {
    await pendingConfigSave;
    const now = new Date();
    const hh = String(now.getHours()).padStart(2, "0");
    const mm = String(now.getMinutes()).padStart(2, "0");
    const optional = usesOptionalCloudProvider();
    const created = await EchoNative.startSession({
      title: `实时录音 ${hh}:${mm}`,
      sourceType: inputSource(),
      micDevice: micDevice(),
      micNoiseSuppression: micNoiseSuppression(),
      codec: audioCodec(),
      asrMode: asrMode(),
      localModel: localModel(),
      vadSilenceMs: vadSilenceMs(),
      cloudProvider: cloudProvider(),
      cloudEndpoint: optional ? iflytekEndpoint() : cloudEndpoint(),
      cloudApiKey: optional ? iflytekApiKey() : cloudApiKey(),
      cloudApiSecret: optional ? iflytekApiSecret() : undefined,
      simulateInput,
    });
    sessions.update((prev) => [created, ...prev.filter((s) => s.id !== created.id)]);
    activeSessionId.set(created.id);
    playbackSessionId.set(created.id);
    isPlaying.set(false);
    currentMs.set(0);
    segments.set([]);
    waveformBars.set(new Array(136).fill(0.12));

    recElapsedSeconds.set(0);
    recSessionId.set(created.id);
    recState.set("recording");
    interimText.set("");
    interimUtteranceId.set("");
    hudVisible.set(true);
    showToast("已开始录音");
  } catch (err) {
    showToast(`无法开始录音: ${(err as Error).message}`);
  }
}

export async function stopRecording() {
  const sid = recSessionId();
  if (recState() === "idle" || !sid) return;
  try {
    const finalized = await EchoNative.stopSession(sid);
    recState.set("idle");
    recSessionId.set(null);
    audioLevel.set(0);
    interimText.set("");
    interimUtteranceId.set("");

    sessions.update((prev) => prev.map((s) => (s.id === finalized.id ? finalized : s)));
    if (activeSessionId() === finalized.id) {
      const [segs, bars] = await Promise.all([
        EchoNative.getSessionSegments(finalized.id),
        EchoNative.getWaveform(finalized.id, 136),
      ]);
      segments.set(segs);
      waveformBars.set(bars);
    }
    await refreshStorageAndModels();
    showToast("已停止并保存");
  } catch (err) {
    showToast(`停止录音失败: ${(err as Error).message}`);
  }
}

export async function togglePauseRecording() {
  const sid = recSessionId();
  if (!sid) return;
  try {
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
  } catch (err) {
    showToast(`操作失败: ${(err as Error).message}`);
  }
}

export async function toggleSegmentBookmark(segId: number) {
  try {
    const next = await EchoNative.toggleBookmark(segId);
    segments.update((list) =>
      list.map((s) => (s.id === segId ? { ...s, isBookmarked: next } : s)),
    );
    const sid = activeSessionId();
    if (sid) {
      const refreshed = await EchoNative.listSessions(
        searchQuery().trim() ? searchQuery().trim() : null,
        200,
        0,
      );
      sessions.set(refreshed);
    }
    showToast(next ? "已打书签" : "已取消书签");
  } catch (err) {
    showToast(`书签操作失败: ${(err as Error).message}`);
  }
}

export async function bookmarkLatest() {
  const targetId = recState() !== "idle" ? recSessionId() : activeSessionId();
  if (!targetId) {
    showToast("暂无可标记字幕");
    return;
  }
  try {
    const markedId = await EchoNative.bookmarkLatest(targetId);
    if (markedId === null) {
      showToast("暂无可标记字幕");
      return;
    }
    if (activeSessionId() === targetId) {
      segments.update((list) =>
        list.map((s) => (s.id === markedId ? { ...s, isBookmarked: true } : s)),
      );
    }
    const refreshed = await EchoNative.listSessions(
      searchQuery().trim() ? searchQuery().trim() : null,
      200,
      0,
    );
    sessions.set(refreshed);
    showToast("已打书签");
  } catch (err) {
    showToast(`打书签失败: ${(err as Error).message}`);
  }
}

export async function renameActiveSession(newTitle: string) {
  const sess = activeSession();
  const trimmed = newTitle.trim();
  if (!sess || !trimmed || trimmed === sess.title) return;
  const ok = await EchoNative.renameSession(sess.id, trimmed);
  if (ok) {
    sessions.update((list) =>
      list.map((s) => (s.id === sess.id ? { ...s, title: trimmed } : s)),
    );
    showToast("已重命名会话");
  }
}

export async function deleteSegmentById(segId: number) {
  try {
    const removed = segments().find((s) => s.id === segId);
    const ok = await EchoNative.deleteSegment(segId);
    if (!ok) return;

    segments.update((list) => list.filter((s) => s.id !== segId));
    if (removed) {
      sessions.update((list) =>
        list.map((s) =>
          s.id === removed.sessionId
            ? {
                ...s,
                segmentCount: Math.max(0, s.segmentCount - 1),
                bookmarkCount: removed.isBookmarked
                  ? Math.max(0, s.bookmarkCount - 1)
                  : s.bookmarkCount,
              }
            : s,
        ),
      );
    }
    await refreshStorageAndModels();
    showToast("已删除录音片段");
  } catch (err) {
    showToast(`删除片段失败: ${(err as Error).message}`);
  }
}

export async function deleteSessionById(sessionId: string) {
  try {
    const ok = await EchoNative.deleteSession(sessionId);
    if (!ok) return;
    sessions.update((list) => list.filter((s) => s.id !== sessionId));
    if (activeSessionId() === sessionId) {
      const next = sessions()[0];
      if (next) await selectSession(next.id);
      else {
        activeSessionId.set(null);
        segments.set([]);
        waveformBars.set(new Array(136).fill(0.12));
      }
    }
    await refreshStorageAndModels();
    showToast("已删除会话");
  } catch (err) {
    showToast(`删除会话失败: ${(err as Error).message}`);
  }
}

let seekSeq = 0;

export async function seekAndPlay(ms: number) {
  const sess = activeSession();
  if (!sess) return;
  const seq = ++seekSeq;
  const clamped = Math.max(0, Math.min(Math.max(sess.durationMs, 1000), Math.round(ms)));
  currentMs.set(clamped);
  playbackSessionId.set(sess.id);
  try {
    await EchoNative.playSegment(sess.id, clamped, playbackRate());
    if (seq === seekSeq) {
      isPlaying.set(true);
    }
  } catch (err) {
    if (seq === seekSeq) {
      isPlaying.set(false);
      showToast(`播放失败: ${(err as Error).message}`);
    }
  }
}

export async function togglePlayPause() {
  const sess = activeSession();
  if (!sess) return;
  if (isPlaying()) {
    await EchoNative.pausePlayback();
    isPlaying.set(false);
    return;
  }
  const dur = Math.max(sess.durationMs, 1000);
  const pos = currentMs() >= dur ? 0 : currentMs();
  await seekAndPlay(pos);
}

export async function skipBy(deltaMs: number) {
  const sess = activeSession();
  if (!sess) return;
  const dur = Math.max(sess.durationMs, 1000);
  const next = Math.max(0, Math.min(dur, currentMs() + deltaMs));
  currentMs.set(next);
  if (isPlaying() && playbackSessionId() === sess.id) {
    await EchoNative.seekPlayback(next);
  }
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
  const clamped = Math.max(0, Math.min(1, volume));
  playbackVolume.set(clamped);
  if (clamped > 0.001) {
    lastNonZeroVolume = clamped;
    playbackMuted.set(false);
  } else {
    playbackMuted.set(true);
  }
  await EchoNative.setPlaybackVolume(clamped);
}

export async function togglePlaybackMute() {
  if (playbackMuted() || playbackVolume() <= 0.001) {
    const restore = lastNonZeroVolume > 0.001 ? lastNonZeroVolume : 0.8;
    playbackMuted.set(false);
    playbackVolume.set(restore);
    await EchoNative.setPlaybackVolume(restore);
  } else {
    lastNonZeroVolume = playbackVolume();
    playbackMuted.set(true);
    await EchoNative.setPlaybackVolume(0);
  }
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
  if (opacity < 100) hudTranslucentOpacity.set(opacity);
  hudSolid.set(opacity === 100);
}

export async function toggleInputSource() {
  const next = inputSource() === "mic" ? "mixed" : "mic";
  await persistConfig({ inputSource: next });
  showToast(next === "mixed" ? "音源：系统 + 麦克风" : "音源：麦克风");
}

export async function toggleAutoLaunch() {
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
}

export async function openExportModal(format?: ExportFormat) {
  const sess = activeSession();
  if (!sess) return;
  if (format) exportFormat.set(format);
  exportOpen.set(true);
  await refreshExportPreview();
}

export async function refreshExportPreview() {
  const sess = activeSession();
  if (!sess) return;
  try {
    const preview = await EchoNative.previewExport(sess.id, exportFormat());
    exportPreview.set(preview);
  } catch (err) {
    showToast(`生成导出预览失败: ${(err as Error).message}`);
  }
}

export async function copyExportContent() {
  const text = exportPreview().content;
  if (!text) return;
  try {
    await Clipboard.writeText(text);
    showToast("已复制");
  } catch (err) {
    showToast(`复制失败: ${(err as Error).message}`);
  }
}

export async function saveExportWithDialog() {
  const sess = activeSession();
  if (!sess) return;
  try {
    const savedPath = await EchoNative.exportSessionDialog(sess.id, exportFormat());
    if (savedPath) {
      showToast(`已导出 .${exportFormat()}`);
      exportOpen.set(false);
    }
  } catch (err) {
    showToast(`导出失败: ${(err as Error).message}`);
  }
}

export async function rebuildFts() {
  try {
    await EchoNative.rebuildFtsIndex();
    showToast("已重建 FTS5 trigram 全文索引");
  } catch (err) {
    showToast(`重建索引失败: ${(err as Error).message}`);
  }
}

export async function openDataFolder() {
  try {
    await EchoNative.openDataDir();
  } catch (err) {
    showToast(`打开目录失败: ${(err as Error).message}`);
  }
}

export async function startAudioTest(deviceOverride?: string) {
  try {
    audioTestError.set(null);
    audioTestLevel.set(0);
    audioTestPeak.set(0);
    audioTestDb.set(-96);
    audioTestHasSignal.set(false);
    audioTestElapsedMs.set(0);
    audioTestWarningBadge.set(null);
    audioTestWarningMessage.set(null);
    const target = deviceOverride ?? micDevice();
    const info = await EchoNative.startAudioTest(target);
    audioTestInfo.set(info);
    audioTestWarningBadge.set(info.warningBadge ?? null);
    audioTestWarningMessage.set(info.warningMessage ?? null);
    audioTestActive.set(true);
  } catch (err) {
    const msg = (err as Error).message || String(err);
    audioTestActive.set(false);
    audioTestError.set(msg);
    showToast(msg);
  }
}

export async function stopAudioTest() {
  audioTestActive.set(false);
  audioTestLevel.set(0);
  audioTestWarningBadge.set(null);
  audioTestWarningMessage.set(null);
  try {
    await EchoNative.stopAudioTest();
  } catch {}
}

export async function testCloudAsr() {
  cloudTestStatus.set("正在连接...");
  try {
    const optional = usesOptionalCloudProvider();
    const res = await EchoNative.testCloudConnection(
      cloudProvider(),
      optional ? iflytekEndpoint() : cloudEndpoint(),
      optional ? iflytekApiKey() : cloudApiKey(),
      optional ? iflytekApiSecret() : undefined,
    );
    cloudTestStatus.set(res.message);
    showToast(res.message);
  } catch (err) {
    const msg = `测试失败: ${(err as Error).message}`;
    cloudTestStatus.set(msg);
    showToast(msg);
  }
}

let initialized = false;
const unsubs: (() => void)[] = [];

export async function initApp(): Promise<void> {
  if (initialized) return;
  initialized = true;

  try {
    const init = await EchoNative.init();
    applyConfigToSignals(init.config);
    devices.set(init.devices);
    systemAudioStatus.set(init.systemAudioStatus);
    optionalCloudProvider.set(init.optionalCloudProvider ?? null);
    storageStats.set(init.storage);
    localModels.set(await EchoNative.listLocalModels());

    if (isDesktopAvailable) {
      Application.launchAtLogin()
        .then((v) => {
          if (v !== autoLaunch()) autoLaunch.set(v);
        })
        .catch(() => {});
    }

    unsubs.push(
      await EchoNative.on("audio_level", (raw) => {
        try {
          const ev = JSON.parse(raw) as { level: number; elapsedMs: number };
          const sid = recSessionId();
          if (!sid || recState() !== "recording") return;

          audioLevel.set(ev.level);
          const elapsedSeconds = Math.floor(ev.elapsedMs / 1000);
          if (elapsedSeconds > recElapsedSeconds()) recElapsedSeconds.set(elapsedSeconds);
          sessions.update((list) =>
            list.map((s) =>
              s.id === sid && ev.elapsedMs > s.durationMs
                ? { ...s, durationMs: ev.elapsedMs }
                : s,
            ),
          );
        } catch {}
      }),
      await EchoNative.on("transcript_interim", (raw) => {
        try {
          const ev = JSON.parse(raw) as {
            utteranceId: string;
            sessionId: string;
            text: string;
            startMs: number;
            endMs: number;
          };
          if (ev.sessionId === recSessionId()) {
            interimUtteranceId.set(ev.utteranceId);
            interimText.set(ev.text);
            interimStartMs.set(ev.startMs);
          }
        } catch {}
      }),
      await EchoNative.on("transcript_final", (raw) => {
        try {
          const ev = JSON.parse(raw) as {
            utteranceId: string;
            segment: SegmentDto;
          };
          const seg = ev.segment;
          if (ev.utteranceId === interimUtteranceId()) {
            interimText.set("");
            interimUtteranceId.set("");
          }
          if (activeSessionId() === seg.sessionId) {
            segments.update((list) => [...list, seg]);
          }
          sessions.update((list) =>
            list.map((s) =>
              s.id === seg.sessionId
                ? {
                    ...s,
                    segmentCount: s.segmentCount + 1,
                    durationMs: Math.max(s.durationMs, seg.endMs),
                  }
                : s,
            ),
          );
        } catch {}
      }),
      await EchoNative.on("session_state", (raw) => {
        try {
          const ev = JSON.parse(raw) as {
            sessionId: string;
            state: string;
            message?: string | null;
          };
          if ((ev.state === "error" || ev.state === "warning") && ev.message) {
            showToast(ev.message);
          }
        } catch {}
      }),
      await EchoNative.on("audio_test_level", (raw) => {
        try {
          const ev = JSON.parse(raw) as {
            level: number;
            peak: number;
            db: number;
            hasSignal: boolean;
            elapsedMs: number;
            warningBadge?: string | null;
            warningMessage?: string | null;
          };
          audioTestLevel.set(ev.level);
          audioTestPeak.set(ev.peak);
          audioTestDb.set(ev.db);
          if (ev.hasSignal) {
            audioTestHasSignal.set(true);
            audioTestWarningBadge.set(null);
            audioTestWarningMessage.set(null);
          } else if (!audioTestHasSignal()) {
            audioTestWarningBadge.set(ev.warningBadge ?? null);
            audioTestWarningMessage.set(ev.warningMessage ?? null);
          }
          audioTestElapsedMs.set(ev.elapsedMs);
        } catch {}
      }),
      await EchoNative.on("playback_progress", (raw) => {
        try {
          if (isScrubbing()) return;
          const ev = JSON.parse(raw) as {
            sessionId: string;
            currentMs: number;
            durationMs: number;
            isPlaying: boolean;
          };
          if (activeSessionId() === ev.sessionId) {
            currentMs.set(ev.currentMs);
          }
          isPlaying.set(ev.isPlaying);
        } catch {}
      }),
    );

    await loadSessions("");
    if (init.recoveredSessions.length > 0) {
      showToast(`已恢复 ${init.recoveredSessions.length} 个未封口录音会话`);
    }
  } catch (err) {
    console.error("Echo init error:", err);
    showToast(`无法初始化 Echo：${(err as Error).message}`);
  } finally {
    appReady.set(true);
  }
}

export function disposeAppListeners() {
  if (audioTestActive()) {
    void stopAudioTest();
  }
  while (unsubs.length > 0) {
    const fn = unsubs.pop();
    try {
      fn?.();
    } catch {}
  }
  initialized = false;
}
