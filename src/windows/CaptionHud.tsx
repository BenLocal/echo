import { Text, View, type JSX } from "nsh";
import { Button, Tooltip } from "nsh/base";
import { Window } from "nsh/desktop";
import { SvgIcon } from "../components/Icons";
import {
  audioLevel,
  bookmarkLatest,
  colors,
  cycleHudSize,
  effectiveFinalColor,
  effectivePendingColor,
  formatTime,
  hudSize,
  hudSolid,
  hudVisible,
  interimText,
  recElapsedMs,
  recSessionId,
  recState,
  activeSessionId,
  segments,
  stopRecording,
  toggleHudSolid,
  togglePauseRecording,
} from "../store/app";
import { HUD_FONT_SIZES } from "../store/theme";

const METER_INDICES = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const SIZE_LABELS = { sm: "S", md: "M", lg: "L" } as const;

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
  onPress: () => void;
  bg?: () => string;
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
        backgroundColor: props.bg ? props.bg() : "transparent",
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

  const statusHint = () => {
    if (isPaused()) return "已暂停";
    if (isRec()) return "监听中";
    return "待机";
  };

  const prevText = () => {
    const list = segments();
    if (!isActive()) {
      return list.length >= 2 ? list[list.length - 2].text : "";
    }
    if (recSessionId() === activeSessionId() && list.length > 0) {
      return list[list.length - 1].text;
    }
    return "";
  };

  const currText = () => {
    const list = segments();
    if (!isActive()) {
      return list.length >= 1 ? list[list.length - 1].text : "";
    }
    return interimText();
  };

  const currIsPending = () => isActive() && Boolean(interimText());
  const currColor = () => {
    if (!isActive()) {
      return effectiveFinalColor();
    }
    return currIsPending() ? effectivePendingColor() : colors().muted;
  };

  return (
    <View
      testID="caption-hud"
      style={{
        flex: 1,
        backgroundColor: hudSolid() ? colors().hudBgSolid : colors().hudBg,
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
                {formatTime(recElapsedMs(), false)}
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

          <HudIconButton
            testID="hud-opacity-btn"
            label="切换背景透明度"
            tip="切换透明 / 实色背景"
            bg={() => (hudSolid() ? colors().surfaceHover : "transparent")}
            onPress={() => void toggleHudSolid()}
          >
            <SvgIcon
              name="opacity"
              size={13}
              color={() => (hudSolid() ? colors().fg : colors().muted)}
            />
          </HudIconButton>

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

      {/* Dual-State Caption Body */}
      <View
        selectable
        style={{
          flex: 1,
          paddingHorizontal: 14,
          paddingVertical: 9,
          justifyContent: "center",
          gap: 4,
        }}
      >
        <If when={Boolean(prevText())}>
          {() => (
            <Text
              testID="hud-prev-line"
              style={{
                numberOfLines: 1,
                textOverflow: "ellipsis",
                fontSize: fontSize(),
                lineHeight: fontSize() * 1.45,
                color: effectiveFinalColor(),
                opacity: 0.72,
              }}
            >
              {prevText()}
            </Text>
          )}
        </If>

        <If when={Boolean(currText())}>
          {() => (
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                paddingLeft: currIsPending() ? 8 : 0,
                borderLeftWidth: currIsPending() ? 2 : 0,
                borderColor: effectivePendingColor(),
              }}
            >
              <Text
                testID="hud-current-line"
                style={{
                  flex: 1,
                  numberOfLines: 1,
                  textOverflow: "ellipsis",
                  fontSize: fontSize(),
                  lineHeight: fontSize() * 1.45,
                  color: currColor(),
                }}
              >
                {currText()}
              </Text>
            </View>
          )}
        </If>
      </View>
    </View>
  );
}

export function CaptionHudWindow() {
  return (
    <Window
      id="caption-hud"
      kind="panel"
      frame="none"
      level="floating"
      workspaces="all"
      transparent
      backdrop={hudSolid() ? "none" : "hud"}
      focusable={false}
      activate={false}
      resizable
      movable
      shadow
      defaultSize={{ width: 640, height: 108 }}
      minSize={{ width: 380, height: 86 }}
      restoreBounds
      open={hudVisible()}
      onOpenChange={({ open }) => hudVisible.set(open)}
    >
      <CaptionHudContent />
    </Window>
  );
}
