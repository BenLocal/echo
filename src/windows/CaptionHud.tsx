import { captionTail, pageOffset } from "../store/timeline";
import { Scroll, Text, View, computed, effect, signal, type ScrollRef } from "nsh";
import { NumberSlider } from "../components/NumberSlider";
import { Button, Popover, Tooltip } from "nsh/base";
import { Window } from "nsh/desktop";
import { SvgIcon, type IconName } from "../components/Icons";
import * as app from "../store/app";
import { HUD_FONT_SIZES } from "../store/theme";

const { colors } = app;

const METER_INDICES = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const SIZE_LABELS = { sm: "S", md: "M", lg: "L" } as const;
const HUD_WINDOW_ID = "caption-hud";
const HUD_DEFAULT_SIZE = { width: 640, height: 108 };

function hudTooltip(text: string | (() => string)) {
  return (
    <Tooltip
      style={{
        backgroundColor: colors().surfaceElevated,
        borderWidth: 1,
        borderColor: colors().border,
        borderRadius: 6,
        paddingHorizontal: 8,
        paddingVertical: 4,
      }}
    >
      <Text class="text-[11px] text-foreground">
        {typeof text === "function" ? text() : text}
      </Text>
    </Tooltip>
  );
}

function HudIconButton(props: {
  testID: string;
  label: string;
  tip?: string | (() => string);
  onPress?: () => void;
  icon: IconName;
  size?: number;
  danger?: boolean;
}) {
  return (
    <Button
      testID={props.testID}
      accessibilityLabel={props.label}
      tooltip={hudTooltip(props.tip ?? (() => props.label))}
      onPress={props.onPress}
      class="w-5.5 h-5.5 rounded-[4px] items-center justify-center bg-transparent"
      hoverStyle={{ backgroundColor: props.danger ? colors().recSoft : colors().surfaceHover }}
    >
      <SvgIcon name={props.icon} size={props.size ?? 13} color={() => props.danger ? colors().rec : colors().muted} />
    </Button>
  );
}

export function CaptionHudContent() {
  const isActive = () => isRec() || isPaused();
  const isRec = () => app.recState() === "recording";
  const isPaused = () => app.recState() === "paused";
  const fontSize = () => HUD_FONT_SIZES[app.hudSize()];
  const lineHeight = () => fontSize() * 1.45;
  // The Linux development host can fall back to its phone-sized layout viewport.
  const windowSize = () => Window.get(HUD_WINDOW_ID)?.state()?.contentBounds.size ?? HUD_DEFAULT_SIZE;

  const statusHint = () => {
    if (app.saving()) return "保存中";
    if (!isActive() && app.transcriptSessionId()) return "转写中";
    if (isPaused()) return "已暂停";
    if (isRec()) return "监听中";
    return "待机";
  };

  const captions = computed(() => captionTail(
    app.transcriptSessionId() && app.transcriptSessionId() !== app.activeSessionId() ? [] : app.segments(),
    app.transcriptSessionId() ? app.interimText() : "",
  ));
  const scroll = signal<ScrollRef | null>(null);
  const viewport = signal({ width: 0, height: 0 });
  const textHeight = signal(0);
  const halfPage = () => Math.max(1, Math.floor(viewport().height / lineHeight() / 2)) * lineHeight();
  let scrollTop = 0;
  let previousPage = "";
  let previousScroll: ScrollRef | null = null;

  effect(() => {
    const ref = scroll();
    const { width, height } = viewport();
    const contentHeight = textHeight();
    const step = halfPage();
    const session = isActive() ? app.recSessionId() : app.activeSessionId();
    if (!ref || !height) return;

    const page = [session, width, height, step].join("/");
    const sameScroll = ref === previousScroll;
    const samePage = sameScroll && page === previousPage;
    previousScroll = ref;
    previousPage = page;
    const offset = pageOffset(height, contentHeight, step, samePage ? scrollTop : 0);
    if (sameScroll && Math.abs(offset - scrollTop) < 0.5) return;
    scrollTop = offset;
    ref.scrollTo({ y: offset, animated: samePage });
  });

  return (
    <View
      testID="caption-hud"
      style={{
        ...windowSize(),
        backgroundColor: app.hudBackgroundColor(),
        borderWidth: 1,
        borderColor: colors().border,
        borderRadius: 11,
        overflow: "hidden",
      }}
    >
      {/* Top Drag Header */}
      <View
        desktop={{ windowDrag: true }}
        class="h-7.5 pl-2.5 pr-2 border-b border-border flex-row items-center justify-between"
      >
        <View class="flex-row items-center gap-2">
          <View
            class="w-[7px] h-[7px] rounded-full"
            style={{
              backgroundColor: isRec()
                ? colors().rec
                : isPaused()
                  ? colors().bookmark
                  : colors().mutedDim,
            }}
          />

          {/* 12-Bar Audio Level Meter */}
          <View class="flex-row items-center gap-0.5 h-3">
            <Each of={METER_INDICES}>
              {(idx) => {
                const barHeight = () => {
                  if (!isRec()) return 3;
                  const dist = Math.abs(idx() - 5.5) / 6;
                  const energy = Math.max(0.15, app.audioLevel());
                  const h = Math.round(energy * (1 - dist * 0.45) * 11);
                  return Math.max(3, Math.min(11, h));
                };
                const barColor = () => {
                  if (!isRec()) return colors().mutedDim;
                  return barHeight() > 8 ? colors().rec : colors().fgSecondary;
                };
                return (
                  <View
                    class="w-0.5 rounded-[1px]" style={{ height: barHeight(), backgroundColor: barColor() }}
                  />
                );
              }}
            </Each>
          </View>

          <Text class="text-[10.5px] text-muted-foreground">{statusHint()}</Text>

          <If when={isActive()}>
            {() => (
              <Text
                testID="hud-timer"
                class="tabular-nums font-mono text-[11px] text-muted-foreground"
              >
                {app.recElapsedText()}
              </Text>
            )}
          </If>
        </View>

        {/* HUD Controls */}
        <View
          desktop={{ windowDrag: false }}
          class="flex-row items-center gap-0.5"
        >
          <HudIconButton
            icon="font-size" testID="hud-size-btn"
            label="切换字幕字号"
            tip={() => `切换字幕字号 (${SIZE_LABELS[app.hudSize()]})`}
            onPress={() => void app.cycleHudSize()}
          />

          <Popover
            offset={6}
            margin={4}
            popupStyle={{
              backgroundColor: colors().surfaceElevated,
              borderWidth: 1,
              borderColor: colors().borderStrong,
              borderRadius: 8,
              paddingHorizontal: 10,
              paddingVertical: 4,
            }}
            trigger={
              <HudIconButton
                icon="opacity" testID="hud-opacity-btn"
                label="调整背景不透明度"
                tip={() => `背景不透明度 ${app.hudBackgroundOpacity()}%`}
              />
            }
          >
            <View
              desktop={{ windowDrag: false }}
              class="flex-row items-center gap-2.5"
            >
              <NumberSlider
                testID="hud-opacity-slider" label="背景不透明度" popover
                value={app.hudBackgroundOpacity()}
                onChange={app.setHudBackgroundOpacity}
                onChangeEnd={() => void app.persistConfig()}
              />
              <Text
                testID="hud-opacity-value"
                class="tabular-nums font-mono w-8.5 text-[11px] text-foreground text-right"
              >
                {app.hudBackgroundOpacity()}%
              </Text>
            </View>
          </Popover>

          <HudIconButton
            icon="bookmark" testID="hud-bookmark-btn"
            label="打书签"
            tip="给当前句打书签"
            onPress={() => void app.bookmarkLatest()}
          />

          <If when={isActive()}>
            {() => (
              <View class="flex-row items-center gap-0.5">
                <HudIconButton
                  icon={isPaused() ? "play" : "pause"} size={12} testID="hud-pause-btn"
                  label={isPaused() ? "继续录音" : "暂停录音"}
                  onPress={() => void app.togglePauseRecording()}
                />

                <HudIconButton
                  icon="stop" size={12} danger testID="hud-stop-btn"
                  label="停止录音"
                  onPress={() => void app.stopRecording()}
                />
              </View>
            )}
          </If>

          <HudIconButton
            icon="close" testID="hud-hide-btn"
            label="隐藏悬浮字幕"
            onPress={() => app.hudVisible.set(false)}
          />
        </View>
      </View>

      <View
        class="flex-1 px-3.5 py-[9px]"
      >
        <Scroll
          testID="hud-caption-scroll"
          ref={(node) => scroll.set(node)}
          onLayout={({ bounds }) => viewport.set(bounds.size)}
          class="flex-1 min-h-0"
          bounces={false}
        >
          <Text
            testID="hud-caption-text"
            onLayout={({ bounds }) => textHeight.set(bounds.size.height)}
            class="shrink-0"
            style={{
              fontSize: fontSize(),
              lineHeight: lineHeight(),
              color: app.effectiveFinalColor(),
              userSelect: "text",
            }}
          >
            {captions().final}
            {captions().final && captions().pending ? " " : ""}
            <Text style={{ color: app.effectivePendingColor() }}>{captions().pending}</Text>
          </Text>
          <View class="shrink-0" style={{ height: halfPage() }} />
        </Scroll>
      </View>

      <View
        testID="hud-resize-right"
        desktop={{ windowResize: "right" }}
        class="absolute right-0 top-7.5 bottom-4 w-2" style={{ cursor: "ew-resize" }}
      />
      <View
        testID="hud-resize-bottom"
        desktop={{ windowResize: "bottom" }}
        class="absolute left-0 right-4 bottom-0 h-2" style={{ cursor: "ns-resize" }}
      />
      <View
        testID="hud-resize-corner"
        accessibilityLabel="拖动调整浮窗大小"
        desktop={{ windowResize: "bottomRight" }}
        class="absolute right-0 bottom-0 w-4 h-4 items-center justify-center"
        style={{ cursor: "nwse-resize" }}
      >
        <SvgIcon name="resize-corner" size={11} color={() => colors().muted} />
      </View>
    </View>
  );
}

export function CaptionHudWindow() {
  return (
    <Window
      id={HUD_WINDOW_ID}
      title="悬浮字幕"
      kind="panel"
      frame="none"
      level="floating"
      workspaces="all"
      transparent
      focusable={false}
      activate={false}
      resizable
      movable
      shadow
      defaultSize={HUD_DEFAULT_SIZE}
      minSize={{ width: 380, height: 86 }}
      restoreBounds
      open={app.hudVisible()}
      onOpenChange={({ open }) => app.hudVisible.set(open)}
    >
      <CaptionHudContent />
    </Window>
  );
}
