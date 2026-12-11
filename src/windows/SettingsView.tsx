import { Clipboard, Scroll, Text, View, effect, signal, type JSX } from "nsh";
import { Button, Input, Slider, Switch } from "nsh/base";
import { EchoNative, type AudioDeviceDto, type LocalModelDto } from "echo-native";
import { SvgIcon, type IconName } from "../components/Icons";
import {
  asrMode,
  audioCodec,
  audioTestActive,
  audioTestDb,
  audioTestElapsedMs,
  audioTestError,
  audioTestHasSignal,
  audioTestInfo,
  audioTestLevel,
  audioTestWarningBadge,
  audioTestWarningMessage,
  autoLaunch,
  builtinCloudProviders,
  cloudApiKey,
  cloudEndpoint,
  cloudProvider,
  cloudProviderSupported,
  cloudTestStatus,
  colors,
  devices,
  echoCancellation,
  effectiveFinalColor,
  effectivePendingColor,
  finalCaptionColor,
  formatBytes,
  hudBackgroundColor,
  hudSize,
  hudSolid,
  inputSource,
  iflytekApiKey,
  iflytekApiSecret,
  iflytekEndpoint,
  keepInBackground,
  localModel,
  localModels,
  micDevice,
  micNoiseSuppression,
  openDataFolder,
  optionalCloudProvider,
  pendingCaptionColor,
  persistConfig,
  rebuildFts,
  recSessionId,
  settingsOpen,
  settingsTab,
  showToast,
  startAudioTest,
  stopAudioTest,
  storageStats,
  systemAudioStatus,
  testCloudAsr,
  theme,
  toggleAutoLaunch,
  usesOptionalCloudProvider,
  vadSilenceMs,
  type HudSize,
  type SettingsTab,
} from "../store/app";
import { FINAL_COLOR_SWATCHES, HUD_FONT_SIZES, PENDING_COLOR_SWATCHES } from "../store/theme";

const NAV_ITEMS: readonly { id: SettingsTab; label: string; icon: IconName }[] = [
  { id: "general", label: "通用", icon: "settings" },
  { id: "audio", label: "音频", icon: "mic" },
  { id: "asr", label: "转写", icon: "wave" },
  { id: "storage", label: "存储与快捷键", icon: "database" },
];

interface ShortcutEntry {
  label: string;
  keys: readonly string[];
}

const SHORTCUTS: readonly ShortcutEntry[] = [
  { label: "搜索转写内容", keys: ["⌘", "K"] },
  { label: "开始 / 停止录音（全局）", keys: ["⌘", "⇧", "R"] },
  { label: "暂停 / 继续录音（全局）", keys: ["⌘", "⇧", "P"] },
  { label: "当前句打书签（全局）", keys: ["⌘", "⇧", "B"] },
  { label: "播放 / 暂停音频", keys: ["Space"] },
  { label: "打开设置", keys: ["⌘", ","] },
];

function SettingsRow(props: {
  label: string;
  desc: string;
  last?: boolean;
  children: JSX.Element;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 16,
        paddingVertical: 14,
        borderBottomWidth: props.last ? 0 : 1,
        borderColor: colors().border,
      }}
    >
      <View style={{ flex: 1, gap: 2 }}>
        <Text style={{ fontSize: 13, fontWeight: "500", color: colors().fg }}>
          {props.label}
        </Text>
        <Text style={{ fontSize: 11.5, color: colors().muted }}>{props.desc}</Text>
      </View>
      <View style={{ flexShrink: 0 }}>{props.children}</View>
    </View>
  );
}

function SegmentedGroup<T extends string>(props: {
  options: readonly { value: T; label: string; testID?: string }[];
  current: () => T;
  onSelect: (val: T) => void;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        backgroundColor: colors().surface,
        borderWidth: 1,
        borderColor: colors().border,
        borderRadius: 6,
        padding: 2,
        gap: 2,
      }}
    >
      <Each of={props.options}>
        {(opt) => {
          const active = () => props.current() === opt().value;
          return (
            <Button
              testID={opt().testID}
              onPress={() => props.onSelect(opt().value)}
              style={{
                paddingHorizontal: 10,
                height: 26,
                borderRadius: 4,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: active() ? colors().surfaceActive : "transparent",
              }}
              hoverStyle={{
                backgroundColor: active() ? colors().surfaceActive : colors().surfaceHover,
              }}
            >
              <Text
                style={{
                  fontSize: 12,
                  fontWeight: active() ? "500" : "400",
                  color: active() ? colors().fg : colors().muted,
                }}
              >
                {opt().label}
              </Text>
            </Button>
          );
        }}
      </Each>
    </View>
  );
}

function ColorSwatchPicker(props: {
  swatches: readonly { hex: string; label: string }[];
  value: () => string | null;
  effective: () => string;
  defaultColor: string;
  inputTestID: string;
  onChange: (hex: string | null) => void;
}) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
      <Each of={props.swatches}>
        {(swatch) => {
          const active = () => props.effective().toLowerCase() === swatch().hex.toLowerCase();
          return (
            <Button
              accessibilityLabel={`选择颜色 ${swatch().label}`}
              onPress={() => props.onChange(swatch().hex)}
              style={{
                width: 18,
                height: 18,
                borderRadius: 999,
                backgroundColor: swatch().hex,
                borderWidth: active() ? 2 : 1,
                borderColor: active() ? colors().fg : colors().borderStrong,
              }}
            />
          );
        }}
      </Each>
      <Input
        testID={props.inputTestID}
        value={props.value() ?? props.defaultColor}
        onChange={({ value }) => {
          if (/^#[0-9a-fA-F]{6}$/.test(value.trim())) {
            props.onChange(value.trim());
          }
        }}
        onSubmit={({ text }) => {
          if (/^#[0-9a-fA-F]{6}$/.test(text.trim())) {
            props.onChange(text.trim());
          }
        }}
        style={{
          width: 74,
          height: 26,
          paddingHorizontal: 6,
          borderRadius: 5,
          borderWidth: 1,
          borderColor: colors().border,
          backgroundColor: colors().surface,
          color: colors().fg,
          fontSize: 11,
        }}
        class="font-mono"
      />
      <Button
        accessibilityLabel="恢复默认颜色"
        onPress={() => props.onChange(null)}
        style={{
          width: 26,
          height: 26,
          borderRadius: 5,
          borderWidth: 1,
          borderColor: colors().border,
          backgroundColor: colors().surface,
          alignItems: "center",
          justifyContent: "center",
        }}
        hoverStyle={{ backgroundColor: colors().surfaceHover }}
      >
        <SvgIcon name="reset" size={12} color={() => colors().muted} />
      </Button>
    </View>
  );
}

function GeneralPane() {
  return (
    <View style={{ gap: 22 }}>
      <View>
        <Text style={{ fontSize: 16, fontWeight: "600", color: colors().fg }}>通用设置</Text>
        <Text style={{ fontSize: 12.5, color: colors().muted, marginTop: 4 }}>
          配置外观主题、悬浮字幕样式和后台行为。
        </Text>
      </View>

      <View>
        <SettingsRow label="外观主题" desc="切换暗黑或浅色界面">
          <SegmentedGroup<"dark" | "light">
            current={() => theme()}
            onSelect={(val) => {
              void persistConfig({ theme: val });
            }}
            options={[
              { value: "dark", label: "暗黑", testID: "theme-dark-btn" },
              { value: "light", label: "浅色", testID: "theme-light-btn" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="HUD 字幕字号" desc="调节悬浮字幕条显示字号">
          <SegmentedGroup<HudSize>
            current={() => hudSize()}
            onSelect={(val) => {
              hudSize.set(val);
              void persistConfig({ hudSize: val });
            }}
            options={[
              { value: "sm", label: "S" },
              { value: "md", label: "M" },
              { value: "lg", label: "L" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="HUD 背景样式" desc="半透明磨砂或实色背景">
          <SegmentedGroup<"translucent" | "solid">
            current={() => (hudSolid() ? "solid" : "translucent")}
            onSelect={(val) => {
              const solid = val === "solid";
              hudSolid.set(solid);
              void persistConfig({ hudSolid: solid });
            }}
            options={[
              { value: "translucent", label: "半透明" },
              { value: "solid", label: "实色" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="已识别字幕颜色" desc="悬浮窗与预览中已确定句子的颜色">
          <ColorSwatchPicker
            swatches={FINAL_COLOR_SWATCHES}
            value={() => finalCaptionColor()}
            effective={() => effectiveFinalColor()}
            defaultColor={theme() === "dark" ? "#ededed" : "#111111"}
            inputTestID="final-color-input"
            onChange={(hex) => {
              finalCaptionColor.set(hex);
              void persistConfig({ finalCaptionColor: hex });
            }}
          />
        </SettingsRow>

        <SettingsRow label="待确定字幕颜色" desc="正在识别中的实时句子高亮色">
          <ColorSwatchPicker
            swatches={PENDING_COLOR_SWATCHES}
            value={() => pendingCaptionColor()}
            effective={() => effectivePendingColor()}
            defaultColor={theme() === "dark" ? "#60a5fa" : "#0284c7"}
            inputTestID="pending-color-input"
            onChange={(hex) => {
              pendingCaptionColor.set(hex);
              void persistConfig({ pendingCaptionColor: hex });
            }}
          />
        </SettingsRow>
      </View>

      {/* Live Caption Preview */}
      <View
        style={{
          padding: 14,
          borderRadius: 8,
          borderWidth: 1,
          borderColor: colors().border,
          backgroundColor: hudBackgroundColor(),
          gap: 6,
        }}
      >
        <Text style={{ fontSize: 10.5, color: colors().muted }} class="font-mono">
          CAPTION PREVIEW
        </Text>
        <Text
          style={{
            fontSize: HUD_FONT_SIZES[hudSize()],
            color: effectiveFinalColor(),
            opacity: 0.78,
          }}
        >
          这是已经确认识别完成的上一句字幕效果。
        </Text>
        <View
          style={{
            borderLeftWidth: 2,
            borderColor: effectivePendingColor(),
            paddingLeft: 8,
          }}
        >
          <Text style={{ fontSize: HUD_FONT_SIZES[hudSize()], color: effectivePendingColor() }}>
            这是正在流式识别中的待确定句子...
          </Text>
        </View>
      </View>

      <View>
        <SettingsRow label="关闭窗口时保持后台常驻" desc="关闭主窗口后继续保留托盘与全局快捷键">
          <Switch
            accessibilityLabel="关闭窗口时保持后台常驻"
            checked={keepInBackground()}
            onChange={({ checked }) => {
              keepInBackground.set(checked);
              void persistConfig({ keepInBackground: checked });
            }}
            style={{ flexDirection: "row", alignItems: "center" }}
            trackStyle={{
              width: 34,
              height: 20,
              borderRadius: 999,
              padding: 2,
              backgroundColor: keepInBackground() ? colors().rec : colors().surfaceHover,
              justifyContent: "center",
            }}
            thumbStyle={{
              width: 16,
              height: 16,
              borderRadius: 999,
              backgroundColor: "#ffffff",
              transform: [{ translateX: keepInBackground() ? 14 : 0 }],
            }}
          />
        </SettingsRow>

        <SettingsRow label="登录系统时自动启动" desc="开机后静默驻留在菜单栏托盘" last>
          <Switch
            accessibilityLabel="登录系统时自动启动"
            checked={autoLaunch()}
            onChange={() => void toggleAutoLaunch()}
            style={{ flexDirection: "row", alignItems: "center" }}
            trackStyle={{
              width: 34,
              height: 20,
              borderRadius: 999,
              padding: 2,
              backgroundColor: autoLaunch() ? colors().rec : colors().surfaceHover,
              justifyContent: "center",
            }}
            thumbStyle={{
              width: 16,
              height: 16,
              borderRadius: 999,
              backgroundColor: "#ffffff",
              transform: [{ translateX: autoLaunch() ? 14 : 0 }],
            }}
          />
        </SettingsRow>
      </View>
    </View>
  );
}

const TEST_METER_BARS = Array.from({ length: 20 }, (_, i) => i);

function AudioPane() {
  const micList = (): AudioDeviceDto[] => {
    const list = devices().filter((d) => !d.isMonitor);
    return list.length > 0
      ? list
      : [{ id: "default", name: "系统默认麦克风", isDefault: true, isMonitor: false }];
  };

  const sysAudioReady = () => !systemAudioStatus().includes("未") && !systemAudioStatus().includes("降级");

  const testBadge = () => {
    if (!audioTestActive()) {
      return { text: "待机", color: colors().muted };
    }
    if (audioTestHasSignal()) {
      return { text: "检测到声音", color: colors().ok };
    }
    if (audioTestWarningBadge()) {
      return { text: audioTestWarningBadge()!, color: colors().bookmark };
    }
    if (audioTestElapsedMs() >= 1500) {
      return { text: "全零静音（请检查权限）", color: colors().bookmark };
    }
    return { text: "正在监听...", color: colors().pending };
  };

  const dbLabel = () => {
    const db = audioTestDb();
    return db <= -90 ? "-∞ dB" : `${db.toFixed(1)} dB`;
  };

  const testHint = () => {
    if (audioTestError()) {
      return audioTestError()!;
    }
    if (audioTestActive()) {
      const info = audioTestInfo();
      const base = info
        ? `${info.deviceName} · ${info.sampleRate} Hz · ${info.channels} ch`
        : "正在采集";
      if (!audioTestHasSignal() && audioTestWarningMessage()) {
        return `${base} · ${audioTestWarningMessage()}`;
      }
      if (!audioTestHasSignal() && audioTestElapsedMs() >= 1500) {
        return `${base} · 持续检测到全零静音：请确认麦克风权限与输入设备状态`;
      }
      return base;
    }
    return "点击「开始测试」对着麦克风说话，实时验证设备采集与系统权限是否正常。";
  };

  return (
    <View style={{ gap: 22 }}>
      <View>
        <Text style={{ fontSize: 16, fontWeight: "600", color: colors().fg }}>音频配置</Text>
        <Text style={{ fontSize: 12.5, color: colors().muted, marginTop: 4 }}>
          管理输入源、采集设备与无损单文件编码格式。
        </Text>
      </View>

      <View>
        <SettingsRow label="默认输入源" desc="切换只录麦克风或同时采集系统内录">
          <SegmentedGroup<"mic" | "mixed">
            current={() => inputSource()}
            onSelect={(val) => {
              inputSource.set(val);
              void persistConfig({ inputSource: val });
            }}
            options={[
              { value: "mic", label: "麦克风" },
              { value: "mixed", label: "系统 + 麦克风" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="回声消除" desc="自动模式下，系统声音与麦克风一起录制时开启。设置在下次录音生效">
          <SegmentedGroup<"auto" | "off" | "on">
            current={() => echoCancellation() === null ? "auto" : echoCancellation() ? "on" : "off"}
            onSelect={(value) => void persistConfig({ echoCancellation: value === "auto" ? null : value === "on" })}
            options={[
              { value: "auto", label: "自动", testID: "echo-cancellation-auto" },
              { value: "off", label: "关闭", testID: "echo-cancellation-off" },
              { value: "on", label: "开启", testID: "echo-cancellation-on" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="麦克风降噪" desc="使用 GTCRN 抑制环境噪声，录音期间也可切换">
          <SegmentedGroup<"off" | "on">
            current={() => (micNoiseSuppression() ? "on" : "off")}
            onSelect={(value) => void persistConfig({ micNoiseSuppression: value === "on" })}
            options={[
              { value: "off", label: "关闭", testID: "mic-noise-off" },
              { value: "on", label: "开启", testID: "mic-noise-on" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="音频编码格式" desc="每场录音输出单文件，FLAC 体积比 WAV 小约 55%">
          <SegmentedGroup<string>
            current={() => audioCodec()}
            onSelect={(val) => {
              audioCodec.set(val);
              void persistConfig({ audioCodec: val });
            }}
            options={[
              { value: "FLAC 16kHz", label: "FLAC" },
              { value: "OGG Vorbis", label: "OGG" },
              { value: "WAV 16kHz", label: "WAV" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="系统音频采集状态" desc={systemAudioStatus()} last>
          <View
            style={{
              paddingHorizontal: 9,
              paddingVertical: 4,
              borderRadius: 999,
              borderWidth: 1,
              borderColor: colors().border,
              backgroundColor: colors().surface,
            }}
          >
            <Text
              style={{
                fontSize: 11.5,
                color: sysAudioReady() ? colors().ok : colors().bookmark,
              }}
            >
              {sysAudioReady() ? "已就绪" : "降级为麦克风"}
            </Text>
          </View>
        </SettingsRow>
      </View>

      {/* Live Microphone Input Test Card */}
      <View
        testID="audio-test-card"
        style={{
          padding: 14,
          borderRadius: 8,
          borderWidth: 1,
          borderColor: audioTestError() ? colors().recBorder : colors().border,
          backgroundColor: colors().surface,
          gap: 10,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Text style={{ fontSize: 13, fontWeight: "500", color: colors().fg }}>
              输入音量测试
            </Text>
            <View
              style={{
                paddingHorizontal: 8,
                paddingVertical: 2,
                borderRadius: 999,
                borderWidth: 1,
                borderColor: colors().border,
                backgroundColor: colors().canvas,
              }}
            >
              <Text style={{ fontSize: 11, color: testBadge().color }}>{testBadge().text}</Text>
            </View>
          </View>

          <Button
            testID="audio-test-btn"
            onPress={() => void (audioTestActive() ? stopAudioTest() : startAudioTest())}
            style={{
              height: 28,
              paddingHorizontal: 12,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: audioTestActive() ? colors().recBorder : colors().border,
              backgroundColor: audioTestActive() ? colors().recSoft : colors().surfaceElevated,
              alignItems: "center",
              justifyContent: "center",
            }}
            hoverStyle={{
              backgroundColor: audioTestActive() ? colors().recSoft : colors().surfaceHover,
            }}
          >
            <Text
              style={{
                fontSize: 12,
                fontWeight: "500",
                color: audioTestActive() ? colors().rec : colors().fg,
              }}
            >
              {audioTestActive() ? "停止测试" : "开始测试"}
            </Text>
          </Button>
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
          <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 4, height: 14 }}>
            <Each of={TEST_METER_BARS}>
              {(idx) => {
                const active = () => audioTestActive() && idx() / TEST_METER_BARS.length < audioTestLevel();
                const barColor = () => {
                  if (!active()) return colors().surfaceElevated;
                  if (idx() >= 17) return colors().rec;
                  if (idx() >= 13) return colors().bookmark;
                  return colors().ok;
                };
                return (
                  <View
                    style={{
                      flex: 1,
                      height: active() ? 10 : 6,
                      borderRadius: 2,
                      backgroundColor: barColor(),
                    }}
                  />
                );
              }}
            </Each>
          </View>

          <Text
            class="tabular-nums font-mono"
            style={{ width: 64, textAlign: "right", fontSize: 11, color: colors().muted }}
          >
            {audioTestActive() ? dbLabel() : "-- dB"}
          </Text>
        </View>

        <Text
          style={{
            fontSize: 11.5,
            color: audioTestError() ? colors().rec : colors().muted,
          }}
        >
          {testHint()}
        </Text>
      </View>

      <View style={{ gap: 8 }}>
        <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors().fgSecondary }}>
          输入设备列表
        </Text>
        <Each of={micList()}>
          {(dev) => {
            const selected = () =>
              micDevice() === dev().name || (micDevice() === "default" && dev().isDefault);
            return (
              <Button
                onPress={() => {
                  micDevice.set(dev().name);
                  void persistConfig({ micDevice: dev().name });
                  if (audioTestActive()) {
                    void startAudioTest(dev().name);
                  }
                }}
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  paddingHorizontal: 12,
                  paddingVertical: 10,
                  borderRadius: 7,
                  borderWidth: 1,
                  borderColor: selected() ? colors().fg : colors().border,
                  backgroundColor: selected() ? colors().surfaceActive : colors().surface,
                }}
                hoverStyle={{ backgroundColor: colors().surfaceHover }}
              >
                <View style={{ gap: 2 }}>
                  <Text style={{ fontSize: 12.5, color: colors().fg, fontWeight: "500" }}>
                    {dev().name}
                  </Text>
                  <Text style={{ fontSize: 11, color: colors().muted }} class="font-mono">
                    {dev().id}
                  </Text>
                </View>
                <If when={dev().isDefault}>
                  {() => <Text style={{ fontSize: 11, color: colors().muted }}>系统默认</Text>}
                </If>
              </Button>
            );
          }}
        </Each>
      </View>
    </View>
  );
}

function AsrPane() {
  const showKey = signal(false);
  const providerOptions = () => {
    const optional = optionalCloudProvider();
    const names = optional ? [...builtinCloudProviders, optional] : builtinCloudProviders;
    return names.map((name) => ({ value: name, label: name }));
  };
  const runningEngine = signal<{ sessionId: string; name: string } | null>(null);
  const engineStatusAvailable = typeof EchoNative.getRecordingAsrEngine === "function";

  effect(() => {
    const sessionId = recSessionId();
    if (!sessionId || !engineStatusAvailable) return;

    void EchoNative.getRecordingAsrEngine(sessionId)
      .catch(() => null)
      .then((name) => {
        if (recSessionId() === sessionId) {
          runningEngine.set({ sessionId, name: name ?? "引擎状态不可用" });
        }
      });
  });

  const engineName = () => {
    const sessionId = recSessionId();
    if (sessionId) {
      if (!engineStatusAvailable) return "引擎状态不可用";
      const engine = runningEngine();
      return engine?.sessionId === sessionId ? engine.name : "正在读取引擎…";
    }
    if (asrMode() === "cloud") {
      return cloudProviderSupported() ? cloudProvider() : `${cloudProvider()}（不可用）`;
    }
    const model = localModels().find((item) => item.id === localModel());
    if (!model) return "正在检测本地模型…";
    return model.downloaded ? model.name : "VAD 回退（仅检测语音）";
  };

  const cloudInputStyle = () => ({
    height: 32,
    paddingHorizontal: 10,
    borderRadius: 6,
    borderWidth: 1,
    borderColor: colors().border,
    backgroundColor: colors().surface,
    color: colors().fg,
    fontSize: 12.5,
  });

  return (
    <View style={{ gap: 22 }}>
      <View>
        <Text style={{ fontSize: 16, fontWeight: "600", color: colors().fg }}>语音转写设置</Text>
        <Text style={{ fontSize: 12.5, color: colors().muted, marginTop: 4 }}>
          选择本地离线模型或云端流式 WebSocket 转写服务。
        </Text>
      </View>

      <View>
        <SettingsRow label="当前转写引擎" desc={recSessionId() ? "本次录音" : "下次录音使用"}>
          <Text testID="current-asr-engine" style={{ fontSize: 13, fontWeight: "600", color: colors().fg }}>
            {engineName()}
          </Text>
        </SettingsRow>

        <SettingsRow label="转写引擎模式" desc="本地离线零外传，或连接云端实时 WebSocket">
          <SegmentedGroup<"local" | "cloud">
            current={() => asrMode()}
            onSelect={(val) => {
              asrMode.set(val);
              void persistConfig({ asrMode: val });
            }}
            options={[
              { value: "local", label: "本地离线" },
              { value: "cloud", label: "云端流式" },
            ]}
          />
        </SettingsRow>

        <SettingsRow label="VAD 断句静默阈值" desc={`${vadSilenceMs()} ms（停顿超过该时长即切分句段）`}>
          <View style={{ width: 170 }}>
            <Slider
              accessibilityLabel="VAD 断句静默阈值"
              min={400}
              max={1500}
              step={100}
              value={vadSilenceMs()}
              onChange={({ value }) => {
                const ms = Array.isArray(value) ? value[0] : value;
                vadSilenceMs.set(ms);
                void persistConfig({ vadSilenceMs: ms });
              }}
              trackStyle={{ height: 22, justifyContent: "center" }}
              indicatorStyle={{
                height: 4,
                borderRadius: 999,
                backgroundColor: colors().surfaceHover,
              }}
              rangeStyle={{ borderRadius: 999, backgroundColor: colors().fg }}
              thumbStyle={{
                width: 14,
                height: 14,
                borderRadius: 999,
                backgroundColor: colors().fg,
              }}
            />
          </View>
        </SettingsRow>
      </View>

      <If when={asrMode() === "local"}>
        {() => (
          <View style={{ gap: 10 }}>
            <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors().fgSecondary }}>
              本地离线模型
            </Text>
            <Each of={localModels()}>
              {(m: () => LocalModelDto) => {
                const selected = () => localModel() === m().id;
                return (
                  <Button
                    onPress={() => {
                      const nextId = m().id === "paraformer" ? "paraformer" : "sensevoice";
                      localModel.set(nextId);
                      void persistConfig({ localModel: nextId });
                    }}
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      padding: 12,
                      borderRadius: 7,
                      borderWidth: 1,
                      borderColor: selected() ? colors().fg : colors().border,
                      backgroundColor: selected() ? colors().surfaceActive : colors().surface,
                    }}
                    hoverStyle={{ backgroundColor: colors().surfaceHover }}
                  >
                    <View style={{ flex: 1, gap: 3 }}>
                      <Text style={{ fontSize: 13, fontWeight: "500", color: colors().fg }}>
                        {m().name}
                      </Text>
                      <Text style={{ fontSize: 11.5, color: colors().muted }}>{m().description}</Text>
                    </View>
                    <View style={{ alignItems: "flex-end", gap: 3 }}>
                      <Text style={{ fontSize: 11, color: colors().muted }} class="font-mono">
                        {m().sizeLabel}
                      </Text>
                      <Text
                        style={{
                          fontSize: 11,
                          color: m().downloaded ? colors().ok : colors().mutedDim,
                        }}
                      >
                        {m().downloaded ? "已安装" : "使用 VAD 回退引擎"}
                      </Text>
                    </View>
                  </Button>
                );
              }}
            </Each>
          </View>
        )}
      </If>

      <If when={asrMode() === "cloud"}>
        {() => (
          <View style={{ gap: 12 }}>
            <SettingsRow label="云端服务商" desc={cloudProviderSupported() ? "选择实时转写服务" : "所选服务不可用，请选择其他服务"}>
              <SegmentedGroup<string>
                current={() => cloudProvider()}
                onSelect={(val) => {
                  showKey.set(false);
                  cloudTestStatus.set(null);
                  void persistConfig({ cloudProvider: val });
                }}
                options={providerOptions()}
              />
            </SettingsRow>

            <View style={{ gap: 6 }}>
              <Text style={{ fontSize: 12, color: colors().fgSecondary }}>WebSocket 地址</Text>
              <Input
                accessibilityLabel="转写 WebSocket 地址"
                disabled={!cloudProviderSupported()}
                value={usesOptionalCloudProvider() ? iflytekEndpoint() : cloudEndpoint()}
                placeholder={usesOptionalCloudProvider() ? "ws://主机:端口" : "wss://api.deepgram.com/v1/listen"}
                onChange={({ value }) => {
                  cloudTestStatus.set(null);
                  void persistConfig(usesOptionalCloudProvider() ? { iflytekEndpoint: value } : { cloudEndpoint: value });
                }}
                style={cloudInputStyle()}
              />
            </View>

            <If when={cloudProviderSupported()}>
              {() => (
                <View style={{ gap: 6 }}>
                  <Text style={{ fontSize: 12, color: colors().fgSecondary }}>API Key</Text>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <Input
                      accessibilityLabel="转写 API Key"
                      masked={!showKey()}
                      value={usesOptionalCloudProvider() ? iflytekApiKey() : cloudApiKey()}
                      placeholder={usesOptionalCloudProvider() ? "填写服务的 API Key" : "可选（FunASR 内网可留空）"}
                      onChange={({ value }) => {
                        cloudTestStatus.set(null);
                        void persistConfig(usesOptionalCloudProvider() ? { iflytekApiKey: value } : { cloudApiKey: value });
                      }}
                      style={{ ...cloudInputStyle(), flex: 1 }}
                    />
                    <Button
                      accessibilityLabel="切换密钥可见性"
                      onPress={() => showKey.set(!showKey())}
                      style={{
                        width: 32,
                        height: 32,
                        borderRadius: 6,
                        borderWidth: 1,
                        borderColor: colors().border,
                        backgroundColor: colors().surface,
                        alignItems: "center",
                        justifyContent: "center",
                      }}
                      hoverStyle={{ backgroundColor: colors().surfaceHover }}
                    >
                      <SvgIcon name="eye" size={14} color={() => colors().muted} />
                    </Button>
                  </View>
                  <If when={usesOptionalCloudProvider()}>
                    {() => (
                      <>
                        <Text style={{ fontSize: 12, color: colors().fgSecondary }}>API Secret</Text>
                        <Input
                          accessibilityLabel="转写 API Secret"
                          masked={!showKey()}
                          value={iflytekApiSecret()}
                          placeholder="填写服务的签名密钥"
                          onChange={({ value }) => {
                            cloudTestStatus.set(null);
                            void persistConfig({ iflytekApiSecret: value });
                          }}
                          style={cloudInputStyle()}
                        />
                      </>
                    )}
                  </If>
                </View>
              )}
            </If>

            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Button
                onPress={() => void testCloudAsr()}
                disabled={!cloudProviderSupported()}
                style={{
                  height: 32,
                  paddingHorizontal: 12,
                  borderRadius: 6,
                  borderWidth: 1,
                  borderColor: colors().border,
                  backgroundColor: colors().surfaceElevated,
                  alignItems: "center",
                  justifyContent: "center",
                }}
                hoverStyle={{ backgroundColor: colors().surfaceHover }}
              >
                <Text style={{ fontSize: 12, color: colors().fg }}>测试连接</Text>
              </Button>
              <If when={Boolean(cloudTestStatus())}>
                {() => (
                  <Text style={{ fontSize: 11.5, color: colors().muted }}>
                    {cloudTestStatus() ?? ""}
                  </Text>
                )}
              </If>
            </View>
          </View>
        )}
      </If>
    </View>
  );
}

function StoragePane() {
  const stats = () => storageStats();
  const totalBytes = () => Math.max(1, stats().totalBytes);
  const ratio = (part: number) => Math.max(4, Math.round((part / totalBytes()) * 100));

  return (
    <View style={{ gap: 22 }}>
      <View>
        <Text style={{ fontSize: 16, fontWeight: "600", color: colors().fg }}>存储与快捷键</Text>
        <Text style={{ fontSize: 12.5, color: colors().muted, marginTop: 4 }}>
          所有音频文件、SQLite 索引和离线模型都保存在本地应用数据目录。
        </Text>
      </View>

      {/* Data Directory */}
      <View style={{ gap: 6 }}>
        <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors().fgSecondary }}>
          数据目录
        </Text>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Input
            readonly
            value={stats().dataDir}
            style={{
              flex: 1,
              height: 32,
              paddingHorizontal: 10,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: colors().border,
              backgroundColor: colors().surface,
              color: colors().muted,
              fontSize: 11.5,
            }}
            class="font-mono"
          />
          <Button
            onPress={() => {
              const dir = stats().dataDir;
              if (dir) {
                Clipboard.writeText(dir);
                showToast("已复制数据目录路径");
              }
            }}
            style={{
              height: 32,
              paddingHorizontal: 11,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: colors().border,
              backgroundColor: colors().surface,
              alignItems: "center",
              justifyContent: "center",
            }}
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <Text style={{ fontSize: 12, color: colors().fg }}>复制</Text>
          </Button>
          <Button
            onPress={() => void openDataFolder()}
            style={{
              height: 32,
              paddingHorizontal: 11,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: colors().border,
              backgroundColor: colors().surface,
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
            }}
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon name="folder" size={13} color={() => colors().muted} />
            <Text style={{ fontSize: 12, color: colors().fg }}>打开目录</Text>
          </Button>
        </View>
      </View>

      {/* Storage Breakdown */}
      <View
        style={{
          padding: 14,
          borderRadius: 8,
          borderWidth: 1,
          borderColor: colors().border,
          backgroundColor: colors().surface,
          gap: 10,
        }}
      >
        <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
          <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors().fg }}>
            空间占用 ({stats().sessionCount} 个会话)
          </Text>
          <Text style={{ fontSize: 12, color: colors().muted }} class="font-mono">
            {formatBytes(stats().totalBytes)}
          </Text>
        </View>

        <View
          style={{
            height: 8,
            borderRadius: 999,
            backgroundColor: colors().surfaceElevated,
            flexDirection: "row",
            overflow: "hidden",
            gap: 2,
          }}
        >
          <View style={{ flex: ratio(stats().audioBytes), backgroundColor: colors().rec }} />
          <View style={{ flex: ratio(stats().dbBytes), backgroundColor: colors().pending }} />
          <View style={{ flex: ratio(stats().modelBytes), backgroundColor: colors().bookmark }} />
        </View>

        <View style={{ flexDirection: "row", gap: 16, flexWrap: "wrap" }}>
          <Text style={{ fontSize: 11.5, color: colors().muted }}>
            音频文件：{formatBytes(stats().audioBytes)}
          </Text>
          <Text style={{ fontSize: 11.5, color: colors().muted }}>
            数据库与索引：{formatBytes(stats().dbBytes)}
          </Text>
          <Text style={{ fontSize: 11.5, color: colors().muted }}>
            离线模型：{formatBytes(stats().modelBytes)}
          </Text>
        </View>

        <View style={{ flexDirection: "row", gap: 8, marginTop: 4 }}>
          <Button
            testID="rebuild-fts-btn"
            onPress={() => void rebuildFts()}
            style={{
              height: 30,
              paddingHorizontal: 12,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: colors().border,
              backgroundColor: colors().surfaceElevated,
              alignItems: "center",
              justifyContent: "center",
            }}
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <Text style={{ fontSize: 12, color: colors().fg }}>重建全文索引</Text>
          </Button>
        </View>
      </View>

      {/* Shortcut List */}
      <View style={{ gap: 8 }}>
        <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors().fgSecondary }}>
          快捷键列表
        </Text>
        <View
          style={{
            borderRadius: 8,
            borderWidth: 1,
            borderColor: colors().border,
            backgroundColor: colors().surface,
            overflow: "hidden",
          }}
        >
          <Each of={SHORTCUTS}>
            {(sc, idx) => (
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  paddingHorizontal: 12,
                  paddingVertical: 9,
                  borderBottomWidth: idx() < SHORTCUTS.length - 1 ? 1 : 0,
                  borderColor: colors().border,
                }}
              >
                <Text style={{ fontSize: 12.5, color: colors().fgSecondary }}>{sc().label}</Text>
                <View style={{ flexDirection: "row", gap: 4 }}>
                  <Each of={sc().keys}>
                    {(k) => (
                      <View
                        style={{
                          minWidth: 22,
                          height: 20,
                          paddingHorizontal: 6,
                          borderRadius: 4,
                          borderWidth: 1,
                          borderColor: colors().borderStrong,
                          backgroundColor: colors().surfaceElevated,
                          alignItems: "center",
                          justifyContent: "center",
                        }}
                      >
                        <Text style={{ fontSize: 11, color: colors().fg }} class="font-mono">
                          {k()}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            )}
          </Each>
        </View>
      </View>
    </View>
  );
}

export function SettingsView() {
  return (
    <View testID="settings-view" style={{ flex: 1, flexDirection: "row", overflow: "hidden" }}>
      {/* Left 214px Settings Nav */}
      <View
        style={{
          width: 214,
          backgroundColor: colors().surface,
          borderRightWidth: 1,
          borderColor: colors().border,
          padding: 12,
          gap: 12,
        }}
      >
        <Button
          testID="settings-back-btn"
          onPress={() => {
            if (audioTestActive()) void stopAudioTest();
            settingsOpen.set(false);
          }}
          style={{
            height: 32,
            paddingHorizontal: 10,
            borderRadius: 6,
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
          }}
          hoverStyle={{ backgroundColor: colors().surfaceHover }}
        >
          <SvgIcon name="back" size={14} color={() => colors().muted} />
          <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors().fg }}>设置</Text>
        </Button>

        <View style={{ gap: 2 }}>
          <Each of={NAV_ITEMS}>
            {(item) => {
              const active = () => settingsTab() === item().id;
              return (
                <Button
                  testID={`settings-tab-${item().id}`}
                  onPress={() => {
                    if (item().id !== "audio" && audioTestActive()) {
                      void stopAudioTest();
                    }
                    settingsTab.set(item().id);
                  }}
                  style={{
                    height: 34,
                    paddingHorizontal: 10,
                    borderRadius: 6,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 9,
                    backgroundColor: active() ? colors().surfaceActive : "transparent",
                  }}
                  hoverStyle={{
                    backgroundColor: active() ? colors().surfaceActive : colors().surfaceHover,
                  }}
                >
                  <SvgIcon
                    name={item().icon}
                    size={14}
                    color={() => (active() ? colors().fg : colors().muted)}
                  />
                  <Text
                    style={{
                      fontSize: 13,
                      fontWeight: active() ? "500" : "400",
                      color: active() ? colors().fg : colors().muted,
                    }}
                  >
                    {item().label}
                  </Text>
                </Button>
              );
            }}
          </Each>
        </View>
      </View>

      {/* Right Scrollable Settings Content */}
      <Scroll style={{ flex: 1, backgroundColor: colors().canvas }}>
        <View style={{ padding: 28, maxWidth: 680 }}>
          <If when={settingsTab() === "general"}>{() => <GeneralPane />}</If>
          <If when={settingsTab() === "audio"}>{() => <AudioPane />}</If>
          <If when={settingsTab() === "asr"}>{() => <AsrPane />}</If>
          <If when={settingsTab() === "storage"}>{() => <StoragePane />}</If>
        </View>
      </Scroll>
    </View>
  );
}
