import { Scroll, Text, View, computed, effect, signal, type JSX, type ScrollRef } from "nsh";
import { Button, Popover, Slider, Tooltip } from "nsh/base";
import { Window } from "nsh/desktop";
import { SvgIcon } from "../components/Icons";
import {
  audioLevel,
  bookmarkLatest,
  colors,
  cycleHudSize,
  effectiveFinalColor,
  effectivePendingColor,
  hudBackgroundColor,
  hudBackgroundOpacity,
  hudSize,
  hudVisible,
  interimText,
  recElapsedText,
  recSessionId,
  recState,
  activeSessionId,
  persistConfig,
  segments,
  setHudBackgroundOpacity,
  stopRecording,
  togglePauseRecording,
} from "../store/app";
import { HUD_FONT_SIZES } from "../store/theme";

const METER_INDICES = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const SIZE_LABELS = { sm: "S", md: "M", lg: "L" } as const;
const HUD_WINDOW_ID = "caption-hud";
const HUD_DEFAULT_SIZE = { width: 640, height: 108 };
const HUD_MAX_CHARACTERS = 1_200;

function captionText(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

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
      <Text style={{ fontSize: 11, color: colors().fg }}>
        {typeof text === "function" ? text() : text}
      </Text>
    </Tooltip>
  );
}

function HudIconButton(props: {
  testID?: string;
  label: string | (() => string);
  tip: string | (() => string);
  onPress?: () => void;
  hoverBg?: () => string;
  children: JSX.Element;
}) {
  return (
    <Button
      testID={props.testID}
      accessibilityLabel={typeof props.label === "function" ? props.label() : props.label}
      tooltip={hudTooltip(props.tip)}
      onPress={props.onPress}
      style={{
        width: 22,
        height: 22,
        borderRadius: 4,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "transparent",
      }}
      hoverStyle={{ backgroundColor: props.hoverBg ? props.hoverBg() : colors().surfaceHover }}
    >
      {props.children}
    </Button>
  );
}

export function CaptionHudContent() {
  const isActive = () => recState() !== "idle";
  const isRec = () => recState() === "recording";
  const isPaused = () => recState() === "paused";
  const fontSize = () => HUD_FONT_SIZES[hudSize()];
  const lineHeight = () => fontSize() * 1.45;
  // The Linux development host can fall back to its phone-sized layout viewport.
  const windowSize = () => Window.get(HUD_WINDOW_ID)?.state()?.contentBounds.size ?? HUD_DEFAULT_SIZE;

  const statusHint = () => {
    if (isPaused()) return "已暂停";
    if (isRec()) return "监听中";
    return "待机";
  };

  const pending = computed(() => {
    const text = isActive() ? captionText(interimText()) : "";
    const tail = Array.from(text).slice(-HUD_MAX_CHARACTERS);
    return { text: tail.join(""), length: tail.length };
  });
  const finalText = computed(() => {
    if (isActive() && recSessionId() !== activeSessionId()) {
      return "";
    }

    const pendingLength = pending().length;
    let remaining = HUD_MAX_CHARACTERS - pendingLength - (pendingLength ? 1 : 0);
    const recent: string[] = [];
    const captions = segments();
    for (let index = captions.length - 1; index >= 0 && remaining > 0; index--) {
      const tail = Array.from(captionText(captions[index].text)).slice(-remaining);
      if (tail.length === 0) continue;
      recent.push(tail.join(""));
      remaining -= tail.length + 1;
    }
    return recent.reverse().join(" ");
  });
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
    const session = isActive() ? recSessionId() : activeSessionId();
    if (!ref || !height) return;

    const page = [session, width, height, step].join("/");
    const sameScroll = ref === previousScroll;
    const samePage = sameScroll && page === previousPage;
    previousScroll = ref;
    previousPage = page;
    const overflow = Math.max(0, contentHeight - height);
    const nextPage = Math.ceil(Math.max(0, overflow - 0.5) / step) * step;
    // Keep the current page during interim corrections. The spacer lets a full
    // page advance by half a window even when only one new line has arrived.
    const offset = Math.min(
      overflow ? overflow + step : 0,
      samePage ? Math.max(scrollTop, nextPage) : nextPage,
    );
    if (sameScroll && Math.abs(offset - scrollTop) < 0.5) return;
    scrollTop = offset;
    ref.scrollTo({ y: offset, animated: samePage });
  });

  return (
    <View
      testID="caption-hud"
      style={{
        ...windowSize(),
        backgroundColor: hudBackgroundColor(),
        borderWidth: 1,
        borderColor: colors().border,
        borderRadius: 11,
        overflow: "hidden",
      }}
    >
      {/* Top Drag Header */}
      <View
        desktop={{ windowDrag: true }}
        style={{
          height: 30,
          paddingLeft: 10,
          paddingRight: 8,
          borderBottomWidth: 1,
          borderColor: colors().border,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View
            style={{
              width: 7,
              height: 7,
              borderRadius: 999,
              backgroundColor: isRec()
                ? colors().rec
                : isPaused()
                  ? colors().bookmark
                  : colors().mutedDim,
            }}
          />

          {/* 12-Bar Audio Level Meter */}
          <View style={{ flexDirection: "row", alignItems: "center", gap: 2, height: 12 }}>
            <Each of={METER_INDICES}>
              {(idx) => {
                const barHeight = () => {
                  if (!isRec()) return 3;
                  const dist = Math.abs(idx() - 5.5) / 6;
                  const energy = Math.max(0.15, audioLevel());
                  const h = Math.round(energy * (1 - dist * 0.45) * 11);
                  return Math.max(3, Math.min(11, h));
                };
                const barColor = () => {
                  if (!isRec()) return colors().mutedDim;
                  return barHeight() > 8 ? colors().rec : colors().fgSecondary;
                };
                return (
                  <View
                    style={{
                      width: 2,
                      height: barHeight(),
                      borderRadius: 1,
                      backgroundColor: barColor(),
                    }}
                  />
                );
              }}
            </Each>
          </View>

          <Text style={{ fontSize: 10.5, color: colors().muted }}>{statusHint()}</Text>

          <If when={isActive()}>
            {() => (
              <Text
                testID="hud-timer"
                class="tabular-nums font-mono"
                style={{ fontSize: 11, color: colors().muted }}
              >
                {recElapsedText()}
              </Text>
            )}
          </If>
        </View>

        {/* HUD Controls */}
        <View
          desktop={{ windowDrag: false }}
          style={{ flexDirection: "row", alignItems: "center", gap: 2 }}
        >
          <HudIconButton
            testID="hud-size-btn"
            label="切换字幕字号"
            tip={() => `切换字幕字号 (${SIZE_LABELS[hudSize()]})`}
            onPress={() => void cycleHudSize()}
          >
            <SvgIcon name="font-size" size={13} color={() => colors().muted} />
          </HudIconButton>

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
                testID="hud-opacity-btn"
                label="调整背景不透明度"
                tip={() => `背景不透明度 ${hudBackgroundOpacity()}%`}
              >
                <SvgIcon name="opacity" size={13} color={() => colors().muted} />
              </HudIconButton>
            }
          >
            <View
              desktop={{ windowDrag: false }}
              style={{ flexDirection: "row", alignItems: "center", gap: 10 }}
            >
              <Slider
                testID="hud-opacity-slider"
                accessibilityLabel="背景不透明度"
                min={0}
                max={100}
                value={hudBackgroundOpacity()}
                onChange={({ value }) => {
                  if (typeof value === "number") setHudBackgroundOpacity(value);
                }}
                onChangeEnd={() => void persistConfig()}
                style={{ width: 116 }}
                trackStyle={{ height: 24, justifyContent: "center", paddingHorizontal: 6 }}
                indicatorStyle={{
                  height: 4,
                  borderRadius: 999,
                  backgroundColor: colors().borderStrong,
                }}
                rangeStyle={{ borderRadius: 999, backgroundColor: colors().fg }}
                thumbStyle={{
                  width: 12,
                  height: 12,
                  borderRadius: 999,
                  backgroundColor: colors().fg,
                }}
              />
              <Text
                testID="hud-opacity-value"
                class="tabular-nums font-mono"
                style={{ width: 34, fontSize: 11, color: colors().fg, textAlign: "right" }}
              >
                {hudBackgroundOpacity()}%
              </Text>
            </View>
          </Popover>

          <HudIconButton
            testID="hud-bookmark-btn"
            label="打书签"
            tip="给当前句打书签"
            onPress={() => void bookmarkLatest()}
          >
            <SvgIcon name="bookmark" size={13} color={() => colors().muted} />
          </HudIconButton>

          <If when={isActive()}>
            {() => (
              <View style={{ flexDirection: "row", alignItems: "center", gap: 2 }}>
                <HudIconButton
                  testID="hud-pause-btn"
                  label={() => (isPaused() ? "继续录音" : "暂停录音")}
                  tip={() => (isPaused() ? "继续录音" : "暂停录音")}
                  onPress={() => void togglePauseRecording()}
                >
                  <SvgIcon
                    name={isPaused() ? "play" : "pause"}
                    size={12}
                    color={() => colors().muted}
                  />
                </HudIconButton>

                <HudIconButton
                  testID="hud-stop-btn"
                  label="停止录音"
                  tip="停止录音"
                  hoverBg={() => colors().recSoft}
                  onPress={() => void stopRecording()}
                >
                  <SvgIcon name="stop" size={12} color={() => colors().rec} />
                </HudIconButton>
              </View>
            )}
          </If>

          <HudIconButton
            testID="hud-hide-btn"
            label="隐藏悬浮字幕"
            tip="隐藏悬浮字幕"
            onPress={() => hudVisible.set(false)}
          >
            <SvgIcon name="close" size={13} color={() => colors().muted} />
          </HudIconButton>
        </View>
      </View>

      <View
        style={{
          flex: 1,
          paddingHorizontal: 14,
          paddingVertical: 9,
        }}
      >
        <Scroll
          testID="hud-caption-scroll"
          ref={(node) => scroll.set(node)}
          onLayout={({ bounds }) => viewport.set(bounds.size)}
          style={{ flex: 1, minHeight: 0 }}
          bounces={false}
        >
          <Text
            testID="hud-caption-text"
            onLayout={({ bounds }) => textHeight.set(bounds.size.height)}
            style={{
              flexShrink: 0,
              fontSize: fontSize(),
              lineHeight: lineHeight(),
              color: effectiveFinalColor(),
              userSelect: "text",
            }}
          >
            {finalText()}
            {finalText() && pending().text ? " " : ""}
            <Text style={{ color: effectivePendingColor() }}>{pending().text}</Text>
          </Text>
          <View style={{ height: halfPage(), flexShrink: 0 }} />
        </Scroll>
      </View>

      <View
        testID="hud-resize-right"
        desktop={{ windowResize: "right" }}
        style={{ position: "absolute", right: 0, top: 30, bottom: 16, width: 8, cursor: "ew-resize" }}
      />
      <View
        testID="hud-resize-bottom"
        desktop={{ windowResize: "bottom" }}
        style={{ position: "absolute", left: 0, right: 16, bottom: 0, height: 8, cursor: "ns-resize" }}
      />
      <View
        testID="hud-resize-corner"
        accessibilityLabel="拖动调整浮窗大小"
        desktop={{ windowResize: "bottomRight" }}
        style={{
          position: "absolute",
          right: 0,
          bottom: 0,
          width: 16,
          height: 16,
          alignItems: "center",
          justifyContent: "center",
          cursor: "nwse-resize",
        }}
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
      open={hudVisible()}
      onOpenChange={({ open }) => hudVisible.set(open)}
    >
      <CaptionHudContent />
    </Window>
  );
}
