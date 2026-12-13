import { Clipboard, Scroll, Text, View, effect, signal, type JSX } from "nsh";
import { shortcuts } from "../shortcuts";
import { NumberSlider } from "../components/NumberSlider";
import { Button, Input, Switch } from "nsh/base";
import { EchoNative, type AppConfig, type AudioDeviceDto } from "echo-native";
import { SvgIcon, type IconName } from "../components/Icons";
import * as app from "../store/app";
import { FINAL_COLOR_SWATCHES, HUD_FONT_SIZES, PENDING_COLOR_SWATCHES } from "../store/theme";

const { colors } = app;

const NAV_ITEMS: readonly { id: app.SettingsTab; label: string; icon: IconName }[] = [
  { id: "general", label: "通用", icon: "settings" },
  { id: "audio", label: "音频", icon: "mic" },
  { id: "asr", label: "转写", icon: "wave" },
  { id: "storage", label: "存储与快捷键", icon: "database" },
];

const SHORTCUTS = Object.values(shortcuts);

interface RowLabel {
  label: string;
  desc: string;
}

function SettingsAction(props: {
  label: string;
  run: () => void;
  testID?: string;
  icon?: IconName;
  disabled?: boolean;
}) {
  return (
    <Button
      onPress={props.run} testID={props.testID} disabled={props.disabled}
      class="h-8 px-3 rounded-[6px] border border-border bg-card flex-row items-center justify-center gap-1.5"
      hoverStyle={{ backgroundColor: colors().surfaceHover }}
    >
      <If when={props.icon}>{() => <SvgIcon name={props.icon!} size={13} color={() => colors().muted} />}</If>
      <Text class="text-[12px] text-foreground">{props.label}</Text>
    </Button>
  );
}

function OptionCard(props: RowLabel & {
  selected: boolean;
  onPress: () => void;
  device?: boolean;
  children: JSX.Element;
}) {
  return (
    <Button
      onPress={props.onPress}
      class={props.device
        ? "flex-row items-center justify-between px-3 py-2.5 rounded-[7px] border"
        : "flex-row items-center justify-between p-3 rounded-[7px] border"}
      style={{
        borderColor: props.selected ? colors().fg : colors().border,
        backgroundColor: props.selected ? colors().surfaceActive : colors().surface,
      }}
      hoverStyle={{ backgroundColor: colors().surfaceHover }}
    >
      <View class={props.device ? "flex-1 gap-0.5" : "flex-1 gap-[3px]"}>
        <Text class={props.device ? "text-[12.5px] font-medium text-foreground" : "text-[13px] font-medium text-foreground"}>
          {props.label}
        </Text>
        <Text class={props.device ? "font-mono text-[11px] text-muted-foreground" : "text-[11.5px] text-muted-foreground"}>
          {props.desc}
        </Text>
      </View>
      {props.children}
    </Button>
  );
}

function SettingsRow(props: RowLabel & {
  last?: boolean;
  children: JSX.Element;
}) {
  return (
    <View
      class="flex-row items-center justify-between gap-4 py-3.5 border-border"
      style={{ borderBottomWidth: props.last ? 0 : 1 }}
    >
      <View class="flex-1 gap-0.5">
        <Text class="text-[13px] font-medium text-foreground">
          {props.label}
        </Text>
        <Text class="text-[11.5px] text-muted-foreground">{props.desc}</Text>
      </View>
      <View class="shrink-0">{props.children}</View>
    </View>
  );
}

type ChoiceField = keyof AppConfig & keyof typeof app;

function ChoiceSetting<K extends ChoiceField>(props: RowLabel & {
  field: K;
  options: readonly (readonly [value: ReturnType<typeof app[K]>, label: string, testID?: string])[];
  onSelect?: (value: ReturnType<typeof app[K]>) => void;
}) {
  function select(value: ReturnType<typeof app[K]>) {
    if (props.onSelect) props.onSelect(value);
    else void app.persistConfig({ [props.field]: value });
  }
  return (
    <SettingsRow label={props.label} desc={props.desc}>
      <View class="flex-row bg-card border border-border rounded-[6px] p-0.5 gap-0.5">
        <Each of={props.options}>
          {(opt) => {
            const active = () => app[props.field]() === opt()[0];
            return (
              <Button
                testID={opt()[2]}
                onPress={() => select(opt()[0])}
                class="px-2.5 h-6.5 rounded-[4px] items-center justify-center"
                style={{ backgroundColor: active() ? colors().surfaceActive : "transparent" }}
                hoverStyle={{ backgroundColor: active() ? colors().surfaceActive : colors().surfaceHover }}
              >
                <Text
                  class="text-[12px]"
                  style={{ fontWeight: active() ? "500" : "400", color: active() ? colors().fg : colors().muted }}
                >
                  {opt()[1]}
                </Text>
              </Button>
            );
          }}
        </Each>
      </View>
    </SettingsRow>
  );
}

function ToggleSetting(props: RowLabel & {
  current: () => boolean;
  onChange: (checked: boolean) => void;
  last?: boolean;
}) {
  return (
    <SettingsRow label={props.label} desc={props.desc} last={props.last}>
      <Switch
        accessibilityLabel={props.label}
        checked={props.current()}
        onChange={({ checked }) => props.onChange(checked)}
        style={{ flexDirection: "row", alignItems: "center" }}
        trackStyle={{
          width: 34, height: 20, borderRadius: 999, padding: 2, justifyContent: "center",
          backgroundColor: props.current() ? colors().rec : colors().surfaceHover,
        }}
        thumbStyle={{
          width: 16, height: 16, borderRadius: 999, backgroundColor: "#ffffff",
          transform: [{ translateX: props.current() ? 14 : 0 }],
        }}
      />
    </SettingsRow>
  );
}

function ColorSwatchPicker(props: {
  swatches: readonly { hex: string; label: string }[];
  effective: () => string;
  inputTestID: string;
  onChange: (hex: string | null) => void;
}) {
  const update = (value: string) => {
    if (/^#[0-9a-f]{6}$/i.test(value.trim())) props.onChange(value.trim());
  };
  return (
    <View class="flex-row items-center gap-1.5">
      <Each of={props.swatches}>
        {(swatch) => {
          const active = () => props.effective().toLowerCase() === swatch().hex.toLowerCase();
          return (
            <Button
              accessibilityLabel={`选择颜色 ${swatch().label}`}
              onPress={() => props.onChange(swatch().hex)}
              class="w-4.5 h-4.5 rounded-full"
              style={{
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
        value={props.effective()}
        onChange={({ value }) => update(value)}
        onSubmit={({ text }) => update(text)}
        class="font-mono w-18.5 h-6.5 px-1.5 rounded-[5px] border border-border bg-card text-foreground text-[11px]"
      />
      <Button
        accessibilityLabel="恢复默认颜色"
        onPress={() => props.onChange(null)}
        class="w-6.5 h-6.5 rounded-[5px] border border-border bg-card items-center justify-center"
        hoverStyle={{ backgroundColor: colors().surfaceHover }}
      >
        <SvgIcon name="reset" size={12} color={() => colors().muted} />
      </Button>
    </View>
  );
}

function PaneTitle(props: { title: string; description: string }) {
  return (
    <View>
      <Text class="text-[16px] font-semibold text-foreground">{props.title}</Text>
      <Text class="text-[12.5px] text-muted-foreground mt-1">{props.description}</Text>
    </View>
  );
}

function GeneralPane() {
  return (
    <View class="gap-5.5">
      <PaneTitle title="通用设置" description="配置外观主题、悬浮字幕样式和后台行为。" />

      <View>
        <ChoiceSetting
          label="外观主题" desc="切换暗黑或浅色界面"
          field="theme"
          options={[["dark", "暗黑", "theme-dark-btn"], ["light", "浅色", "theme-light-btn"]]}
        />

        <ChoiceSetting
          label="HUD 字幕字号" desc="调节悬浮字幕条显示字号"
          field="hudSize"
          options={[["sm", "S"], ["md", "M"], ["lg", "L"]]}
        />

        <ChoiceSetting
          label="HUD 背景样式" desc="半透明磨砂或实色背景"
          field="hudSolid"
          options={[[false, "半透明"], [true, "实色"]]}
        />

        <SettingsRow label="已识别字幕颜色" desc="悬浮窗与预览中已确定句子的颜色">
          <ColorSwatchPicker
            swatches={FINAL_COLOR_SWATCHES}
            effective={app.effectiveFinalColor}
            inputTestID="final-color-input"
            onChange={(hex) => void app.persistConfig({ finalCaptionColor: hex })}
          />
        </SettingsRow>

        <SettingsRow label="待确定字幕颜色" desc="正在识别中的实时句子高亮色">
          <ColorSwatchPicker
            swatches={PENDING_COLOR_SWATCHES}
            effective={app.effectivePendingColor}
            inputTestID="pending-color-input"
            onChange={(hex) => void app.persistConfig({ pendingCaptionColor: hex })}
          />
        </SettingsRow>
      </View>

      {/* Live Caption Preview */}
      <View
        class="p-3.5 rounded-[8px] border border-border gap-1.5"
        style={{ backgroundColor: app.hudBackgroundColor() }}
      >
        <Text class="font-mono text-[10.5px] text-muted-foreground">
          CAPTION PREVIEW
        </Text>
        <Text
          style={{
            fontSize: HUD_FONT_SIZES[app.hudSize()],
            color: app.effectiveFinalColor(),
            opacity: 0.78,
          }}
        >
          这是已经确认识别完成的上一句字幕效果。
        </Text>
        <View
          class="pl-2" style={{ borderLeftWidth: 2, borderColor: app.effectivePendingColor() }}
        >
          <Text style={{ fontSize: HUD_FONT_SIZES[app.hudSize()], color: app.effectivePendingColor() }}>
            这是正在流式识别中的待确定句子...
          </Text>
        </View>
      </View>

      <View>
        <ToggleSetting
          label="关闭窗口时保持后台常驻" desc="关闭主窗口后继续保留托盘与全局快捷键"
          current={app.keepInBackground}
          onChange={(checked) => void app.persistConfig({ keepInBackground: checked })}
        />
        <ToggleSetting
          label="登录系统时自动启动" desc="开机后静默驻留在菜单栏托盘"
          current={app.autoLaunch}
          onChange={() => void app.toggleAutoLaunch()}
          last
        />
      </View>
    </View>
  );
}

const TEST_METER_BARS = Array.from({ length: 20 }, (_, i) => i);

function RecordingVolume(props: RowLabel & { field: "micVolume" | "systemVolume" }) {
  const value = app[props.field];
  return (
    <SettingsRow label={props.label} desc={props.desc}>
      <View class="flex-row items-center gap-2">
        <View class="w-36">
          <NumberSlider
            testID={props.field + "-slider"} label={props.label}
            max={200} step={5} thumb={14} value={value()}
            onChange={(percent) => void app.persistConfig({ [props.field]: percent })}
          />
        </View>
        <Text class="tabular-nums w-11 text-right text-[12px] text-foreground">
          {value() === 0 ? "静音" : value() + "%"}
        </Text>
      </View>
    </SettingsRow>
  );
}

function AudioPane() {
  const micList = (): AudioDeviceDto[] => {
    const list = app.devices().filter((d) => !d.isMonitor);
    return list.length > 0
      ? list
      : [{ id: "default", name: "系统默认麦克风", isDefault: true, isMonitor: false }];
  };

  const sysAudioReady = () => !app.systemAudioStatus().includes("未") && !app.systemAudioStatus().includes("降级");

  const testBadge = () => {
    if (!app.audioTestActive()) {
      return { text: "待机", color: colors().muted };
    }
    if (app.audioTestMeter().hasSignal) {
      return { text: "检测到声音", color: colors().ok };
    }
    if (app.audioTestMeter().warningBadge) {
      return { text: app.audioTestMeter().warningBadge!, color: colors().bookmark };
    }
    if (app.audioTestMeter().elapsedMs >= 1500) {
      return { text: "全零静音（请检查权限）", color: colors().bookmark };
    }
    return { text: "正在监听...", color: colors().pending };
  };

  const dbLabel = () => {
    const db = app.audioTestMeter().db;
    return db <= -90 ? "-∞ dB" : `${db.toFixed(1)} dB`;
  };

  const testHint = () => {
    if (app.audioTestError()) {
      return app.audioTestError()!;
    }
    if (app.audioTestActive()) {
      const info = app.audioTestInfo();
      const base = info
        ? `${info.deviceName} · ${info.sampleRate} Hz · ${info.channels} ch`
        : "正在采集";
      if (!app.audioTestMeter().hasSignal && app.audioTestMeter().warningMessage) {
        return `${base} · ${app.audioTestMeter().warningMessage}`;
      }
      if (!app.audioTestMeter().hasSignal && app.audioTestMeter().elapsedMs >= 1500) {
        return `${base} · 持续检测到全零静音：请确认麦克风权限与输入设备状态`;
      }
      return base;
    }
    return "点击「开始测试」对着麦克风说话，实时验证设备采集与系统权限是否正常。";
  };

  return (
    <View class="gap-5.5">
      <PaneTitle title="音频配置" description="管理输入源、采集设备与无损单文件编码格式。" />

      <View>
        <ChoiceSetting
          label="默认输入源" desc="切换只录麦克风或同时采集系统内录"
          field="inputSource"
          options={[["mic", "麦克风"], ["mixed", "系统 + 麦克风"]]}
        />

        <ChoiceSetting
          label="回声消除" desc="自动模式下，系统声音与麦克风一起录制时开启。设置在下次录音生效"
          field="echoCancellation"
          options={[
            [null, "自动", "echo-cancellation-auto"],
            [false, "关闭", "echo-cancellation-off"],
            [true, "开启", "echo-cancellation-on"],
          ]}
        />

        <ChoiceSetting
          label="麦克风降噪" desc="使用 GTCRN 抑制环境噪声，录音期间也可切换"
          field="micNoiseSuppression"
          options={[[false, "关闭", "mic-noise-off"], [true, "开启", "mic-noise-on"]]}
        />

        <ChoiceSetting
          label="自动增益" desc="提升轻声说话的音量，平衡系统声音。混音限幅始终开启"
          field="autoGain"
          options={[[false, "关闭", "auto-gain-off"], [true, "开启", "auto-gain-on"]]}
        />
        <RecordingVolume label="麦克风音量" desc="录音和转写实时生效，0% 静音" field="micVolume" />
        <RecordingVolume label="系统音量" desc="仅影响混合录音，不改变电脑外放音量" field="systemVolume" />

        <ChoiceSetting
          label="音频编码格式" desc="每场录音保存一个文件。此版本选择 OGG 时保存为 FLAC"
          field="audioCodec"
          options={[["FLAC 16kHz", "FLAC"], ["OGG Vorbis", "OGG"], ["WAV 16kHz", "WAV"]]}
        />

        <SettingsRow label="系统音频采集状态" desc={app.systemAudioStatus()} last>
          <View
            class="px-[9px] py-1 rounded-full border border-border bg-card"
          >
            <Text
              class="text-[11.5px]" style={{ color: sysAudioReady() ? colors().ok : colors().bookmark }}
            >
              {sysAudioReady() ? "已就绪" : "降级为麦克风"}
            </Text>
          </View>
        </SettingsRow>
      </View>

      {/* Live Microphone Input Test Card */}
      <View
        testID="audio-test-card"
        class="p-3.5 rounded-[8px] border bg-card gap-2.5"
        style={{ borderColor: app.audioTestError() ? colors().recBorder : colors().border }}
      >
        <View class="flex-row items-center justify-between gap-2.5">
          <View class="flex-row items-center gap-2">
            <Text class="text-[13px] font-medium text-foreground">
              麦克风原始输入测试
            </Text>
            <View
              class="px-2 py-0.5 rounded-full border border-border bg-primary-foreground"
            >
              <Text class="text-[11px]" style={{ color: testBadge().color }}>{testBadge().text}</Text>
            </View>
          </View>

          <Button
            testID="audio-test-btn"
            onPress={() => void (app.audioTestActive() ? app.stopAudioTest() : app.startAudioTest())}
            class="h-7 px-3 rounded-[6px] border items-center justify-center"
            style={{
              borderColor: app.audioTestActive() ? colors().recBorder : colors().border,
              backgroundColor: app.audioTestActive() ? colors().recSoft : colors().surfaceElevated,
            }}
            hoverStyle={{
              backgroundColor: app.audioTestActive() ? colors().recSoft : colors().surfaceHover,
            }}
          >
            <Text
              class="text-[12px] font-medium"
              style={{ color: app.audioTestActive() ? colors().rec : colors().fg }}
            >
              {app.audioTestActive() ? "停止测试" : "开始测试"}
            </Text>
          </Button>
        </View>

        <View class="flex-row items-center gap-2.5">
          <View class="flex-1 flex-row items-center gap-1 h-3.5">
            <Each of={TEST_METER_BARS}>
              {(idx) => {
                const active = () => app.audioTestActive() && idx() / TEST_METER_BARS.length < app.audioTestMeter().level;
                const barColor = () => {
                  if (!active()) return colors().surfaceElevated;
                  if (idx() >= 17) return colors().rec;
                  if (idx() >= 13) return colors().bookmark;
                  return colors().ok;
                };
                return (
                  <View
                    class="flex-1 rounded-[2px]"
                    style={{ height: active() ? 10 : 6, backgroundColor: barColor() }}
                  />
                );
              }}
            </Each>
          </View>

          <Text
            class="tabular-nums font-mono w-16 text-right text-[11px] text-muted-foreground"
          >
            {app.audioTestActive() ? dbLabel() : "-- dB"}
          </Text>
        </View>

        <Text
          class="text-[11.5px]" style={{ color: app.audioTestError() ? colors().rec : colors().muted }}
        >
          {testHint()}
        </Text>
      </View>

      <View class="gap-2">
        <Text class="text-[12.5px] font-medium" style={{ color: colors().fgSecondary }}>
          输入设备列表
        </Text>
        <Each of={micList()}>
          {(dev) => (
            <OptionCard
              device label={dev().name} desc={dev().id}
              selected={app.micDevice() === dev().name || (app.micDevice() === "default" && dev().isDefault)}
              onPress={() => {
                void app.persistConfig({ micDevice: dev().name });
                if (app.audioTestActive()) void app.startAudioTest(dev().name);
              }}
            >
              <If when={dev().isDefault}>
                {() => <Text class="text-[11px] text-muted-foreground">系统默认</Text>}
              </If>
            </OptionCard>
          )}
        </Each>
      </View>
    </View>
  );
}

function CloudInput(props: {
  field: "cloudEndpoint" | "cloudApiKey" | "cloudApiSecret";
  label: string;
  placeholder: string;
  masked?: boolean;
}) {
  return (
    <Input
      testID={props.field}
      accessibilityLabel={props.label}
      disabled={!app.cloudProviderSupported()}
      masked={props.masked}
      value={app.cloudConnection()[props.field] ?? ""}
      placeholder={props.placeholder}
      onChange={({ value }) => app.setCloudField(props.field, value)}
      class="h-8 px-2.5 rounded-[6px] border border-border bg-card text-foreground text-[12.5px]"
      style={props.field === "cloudApiKey" ? { flex: 1 } : undefined}
    />
  );
}

function AsrPane() {
  const showKey = signal(false);
  const providerOptions = () => {
    const optional = app.optionalCloudProvider();
    const names = optional ? [...app.builtinCloudProviders, optional] : app.builtinCloudProviders;
    return names.map((name, i) => [name, name, "cloud-provider-" + i] as const);
  };
  const runningEngine = signal<{ sessionId: string; name: string } | null>(null);
  const engineStatusAvailable = typeof EchoNative.getRecordingAsrEngine === "function";

  effect(() => {
    const sessionId = app.recSessionId();
    if (!sessionId || !engineStatusAvailable) return;

    void EchoNative.getRecordingAsrEngine(sessionId)
      .catch(() => null)
      .then((name) => {
        if (app.recSessionId() === sessionId) {
          runningEngine.set({ sessionId, name: name ?? "引擎状态不可用" });
        }
      });
  });

  const engineName = () => {
    const sessionId = app.recSessionId();
    if (sessionId) {
      if (!engineStatusAvailable) return "引擎状态不可用";
      const engine = runningEngine();
      return engine?.sessionId === sessionId ? engine.name : "正在读取引擎…";
    }
    if (app.asrMode() === "cloud") {
      return app.cloudProviderSupported() ? app.cloudProvider() : `${app.cloudProvider()}（不可用）`;
    }
    const model = app.localModels().find((item) => item.id === app.localModel());
    if (!model) return "正在检测本地模型…";
    return model.downloaded ? model.name : "VAD 回退（仅检测语音）";
  };

  return (
    <View class="gap-5.5">
      <PaneTitle title="语音转写设置" description="选择本地离线模型或云端流式 WebSocket 转写服务。" />

      <View>
        <SettingsRow label="当前转写引擎" desc={app.recSessionId() ? "本次录音" : "下次录音使用"}>
          <Text testID="current-asr-engine" class="text-[13px] font-semibold text-foreground">
            {engineName()}
          </Text>
        </SettingsRow>

        <ChoiceSetting
          label="转写引擎模式" desc="本地离线零外传，或连接云端实时 WebSocket"
          field="asrMode"
          options={[["local", "本地离线", "asr-local"], ["cloud", "云端流式", "asr-cloud"]]}
        />

        <SettingsRow label="VAD 断句静默阈值" desc={`${app.vadSilenceMs()} ms（停顿超过该时长即切分句段）`}>
          <View class="w-42.5">
            <NumberSlider
              testID="vad-silence-slider" label="VAD 断句静默阈值"
              min={400} max={1500} step={100} thumb={14}
              value={app.vadSilenceMs()}
              onChange={(ms) => void app.persistConfig({ vadSilenceMs: ms })}
            />
          </View>
        </SettingsRow>
      </View>

      <If when={app.asrMode() === "local"}>
        {() => (
          <View class="gap-2.5">
            <Text class="text-[12.5px] font-medium" style={{ color: colors().fgSecondary }}>
              本地离线模型
            </Text>
            <Each of={app.localModels()}>
              {(m) => (
                <OptionCard
                  label={m().name} desc={m().description} selected={app.localModel() === m().id}
                  onPress={() => void app.persistConfig({ localModel: m().id === "paraformer" ? "paraformer" : "sensevoice" })}
                >
                  <View class="items-end gap-[3px]">
                    <Text class="font-mono text-[11px] text-muted-foreground">{m().sizeLabel}</Text>
                    <Text class="text-[11px]" style={{ color: m().downloaded ? colors().ok : colors().mutedDim }}>
                      {m().downloaded ? "已安装" : "使用 VAD 回退引擎"}
                    </Text>
                  </View>
                </OptionCard>
              )}
            </Each>
          </View>
        )}
      </If>

      <If when={app.asrMode() === "cloud"}>
        {() => (
          <View class="gap-3">
            <ChoiceSetting
              label="云端服务商"
              desc={app.cloudProviderSupported() ? "选择实时转写服务" : "所选服务不可用，请选择其他服务"}
              field="cloudProvider"
              options={providerOptions()}
              onSelect={(value) => {
                showKey.set(false);
                app.setCloudField("cloudProvider", value);
              }}
            />

            <View class="gap-1.5">
              <Text class="text-[12px]" style={{ color: colors().fgSecondary }}>WebSocket 地址</Text>
              <CloudInput
                field="cloudEndpoint" label="转写 WebSocket 地址"
                placeholder={app.usesOptionalCloudProvider() ? "ws://主机:端口" : "wss://api.deepgram.com/v1/listen"}
              />
            </View>

            <If when={app.cloudProviderSupported()}>
              {() => (
                <View class="gap-1.5">
                  <Text class="text-[12px]" style={{ color: colors().fgSecondary }}>API Key</Text>
                  <View class="flex-row items-center gap-2">
                    <CloudInput
                      field="cloudApiKey" label="转写 API Key" masked={!showKey()}
                      placeholder={app.usesOptionalCloudProvider() ? "填写服务的 API Key" : "可选（FunASR 内网可留空）"}
                    />
                    <Button
                      accessibilityLabel="切换密钥可见性"
                      onPress={() => showKey.set(!showKey())}
                      class="w-8 h-8 rounded-[6px] border border-border bg-card items-center justify-center"
                      hoverStyle={{ backgroundColor: colors().surfaceHover }}
                    >
                      <SvgIcon name="eye" size={14} color={() => colors().muted} />
                    </Button>
                  </View>
                  <If when={app.usesOptionalCloudProvider()}>
                    {() => (
                      <>
                        <Text class="text-[12px]" style={{ color: colors().fgSecondary }}>API Secret</Text>
                        <CloudInput
                          field="cloudApiSecret" label="转写 API Secret" masked={!showKey()}
                          placeholder="填写服务的签名密钥"
                        />
                      </>
                    )}
                  </If>
                </View>
              )}
            </If>

            <View class="flex-row items-center gap-2">
              <SettingsAction run={app.testCloudAsr} disabled={!app.cloudProviderSupported()} label="测试连接" />
              <If when={Boolean(app.cloudTestStatus())}>
                {() => (
                  <Text class="text-[11.5px] text-muted-foreground">
                    {app.cloudTestStatus() ?? ""}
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
  const stats = () => app.storageStats();
  const totalBytes = () => Math.max(1, stats().totalBytes);
  const ratio = (part: number) => Math.max(4, Math.round((part / totalBytes()) * 100));

  return (
    <View class="gap-5.5">
      <PaneTitle title="存储与快捷键" description="所有音频文件、SQLite 索引和离线模型都保存在本地应用数据目录。" />

      {/* Data Directory */}
      <View class="gap-1.5">
        <Text class="text-[12.5px] font-medium" style={{ color: colors().fgSecondary }}>
          数据目录
        </Text>
        <View class="flex-row items-center gap-2">
          <Input
            readonly
            value={stats().dataDir}
            class="font-mono flex-1 h-8 px-2.5 rounded-[6px] border border-border bg-card text-muted-foreground text-[11.5px]"
          />
          <SettingsAction label="复制" run={() => {
            const dir = stats().dataDir;
            if (!dir) return;
            Clipboard.writeText(dir);
            app.showToast("已复制数据目录路径");
          }} />
          <SettingsAction icon="folder" label="打开目录" run={app.openDataFolder} />
        </View>
      </View>

      {/* Storage Breakdown */}
      <View
        class="p-3.5 rounded-[8px] border border-border bg-card gap-2.5"
      >
        <View class="flex-row justify-between items-center">
          <Text class="text-[12.5px] font-medium text-foreground">
            空间占用 ({stats().sessionCount} 个会话)
          </Text>
          <Text class="font-mono text-[12px] text-muted-foreground">
            {app.formatBytes(stats().totalBytes)}
          </Text>
        </View>

        <View
          class="h-2 rounded-full bg-popover flex-row overflow-hidden gap-0.5"
        >
          <View class="bg-destructive" style={{ flex: ratio(stats().audioBytes) }} />
          <View style={{ flex: ratio(stats().dbBytes), backgroundColor: colors().pending }} />
          <View style={{ flex: ratio(stats().modelBytes), backgroundColor: colors().bookmark }} />
        </View>

        <View class="flex-row gap-4 flex-wrap">
          <Text class="text-[11.5px] text-muted-foreground">
            音频文件：{app.formatBytes(stats().audioBytes)}
          </Text>
          <Text class="text-[11.5px] text-muted-foreground">
            数据库与索引：{app.formatBytes(stats().dbBytes)}
          </Text>
          <Text class="text-[11.5px] text-muted-foreground">
            离线模型：{app.formatBytes(stats().modelBytes)}
          </Text>
        </View>

        <View class="flex-row gap-2 mt-1">
          <SettingsAction testID="rebuild-fts-btn" label="重建全文索引" run={app.rebuildFts} />
        </View>
      </View>

      {/* Shortcut List */}
      <View class="gap-2">
        <Text class="text-[12.5px] font-medium" style={{ color: colors().fgSecondary }}>
          快捷键列表
        </Text>
        <View
          class="rounded-[8px] border border-border bg-card overflow-hidden"
        >
          <Each of={SHORTCUTS}>
            {(sc, idx) => (
              <View
                class="flex-row items-center justify-between px-3 py-[9px] border-border"
                style={{ borderBottomWidth: idx() < SHORTCUTS.length - 1 ? 1 : 0 }}
              >
                <Text class="text-[12.5px]" style={{ color: colors().fgSecondary }}>{sc().label}</Text>
                <View class="flex-row gap-1">
                  <Each of={sc().keys}>
                    {(k) => (
                      <View
                        class="min-w-5.5 h-5 px-1.5 rounded-[4px] border bg-popover items-center justify-center"
                        style={{ borderColor: colors().borderStrong }}
                      >
                        <Text class="font-mono text-[11px] text-foreground">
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
    <View testID="settings-view" class="flex-1 flex-row overflow-hidden">
      {/* Left 214px Settings Nav */}
      <View
        class="w-53.5 bg-card border-r border-border p-3 gap-3"
      >
        <Button
          testID="settings-back-btn"
          onPress={() => app.settingsOpen.set(false)}
          class="h-8 px-2.5 rounded-[6px] flex-row items-center gap-2"
          hoverStyle={{ backgroundColor: colors().surfaceHover }}
        >
          <SvgIcon name="back" size={14} color={() => colors().muted} />
          <Text class="text-[13.5px] font-semibold text-foreground">设置</Text>
        </Button>

        <View class="gap-0.5">
          <Each of={NAV_ITEMS}>
            {(item) => {
              const active = () => app.settingsTab() === item().id;
              return (
                <Button
                  testID={`settings-tab-${item().id}`}
                  onPress={() => app.settingsTab.set(item().id)}
                  class="h-8.5 px-2.5 rounded-[6px] flex-row items-center gap-[9px]"
                  style={{ backgroundColor: active() ? colors().surfaceActive : "transparent" }}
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
                    class="text-[13px]"
                    style={{ fontWeight: active() ? "500" : "400", color: active() ? colors().fg : colors().muted }}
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
      <Scroll class="flex-1 bg-primary-foreground">
        <View class="p-7 max-w-170">
          <If when={app.settingsTab() === "general"}>{() => <GeneralPane />}</If>
          <If when={app.settingsTab() === "audio"}>{() => <AudioPane />}</If>
          <If when={app.settingsTab() === "asr"}>{() => <AsrPane />}</If>
          <If when={app.settingsTab() === "storage"}>{() => <StoragePane />}</If>
        </View>
      </Scroll>
    </View>
  );
}
