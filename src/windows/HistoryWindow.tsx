import { Scroll, Text, View, signal, type InputRef, type JSX } from "nsh";
import { Button, Input, Slider } from "nsh/base";
import { Menu, currentWindow } from "nsh/desktop";
import type { SegmentDto, SessionSummary } from "echo-native";
import { ExportModal } from "../components/ExportModal";
import { EchoLogo, SvgIcon } from "../components/Icons";
import { Toast } from "../components/Toast";
import { Waveform } from "../components/Waveform";
import {
  activeSession,
  activeSessionId,
  colors,
  currentMs,
  currentPlayingSegmentId,
  cyclePlaybackRate,
  deleteSegmentById,
  deleteSessionById,
  effectivePendingColor,
  formatDateGroup,
  formatDateLabel,
  formatTime,
  hudVisible,
  inputSource,
  interimStartMs,
  interimText,
  isPlaying,
  onlyBookmarked,
  openExportModal,
  playbackMuted,
  playbackRate,
  playbackVolume,
  recSessionId,
  recState,
  renameActiveSession,
  searchHits,
  searchQuery,
  seekAndPlay,
  segments,
  selectSession,
  sessions,
  setPlaybackVolume,
  settingsOpen,
  skipBy,
  startRecording,
  stopRecording,
  theme,
  toggleInputSource,
  togglePlayPause,
  togglePlaybackMute,
  toggleSegmentBookmark,
  toggleTheme,
  updateSearchQuery,
} from "../store/app";
import { SettingsView } from "./SettingsView";

let searchInputRef: InputRef | undefined;

export function focusSearchInput(): void {
  settingsOpen.set(false);
  searchInputRef?.focus();
}

function TitlebarBtn(props: {
  testID?: string;
  label: string;
  active?: () => boolean;
  onPress: () => void;
  children: JSX.Element;
}) {
  return (
    <Button
      testID={props.testID}
      accessibilityLabel={props.label}
      onPress={props.onPress}
      style={{
        width: 28,
        height: 28,
        borderRadius: 6,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.active && props.active() ? colors().surfaceHover : "transparent",
      }}
      hoverStyle={{ backgroundColor: colors().surfaceHover }}
    >
      {props.children}
    </Button>
  );
}

function CustomTitlebar() {
  const win = currentWindow();
  const bar = () =>
    win?.titleBar() ?? {
      height: 42,
      left: 12,
      right: 12,
    };

  return (
    <View
      desktop={{ windowDrag: true }}
      style={{
        height: Math.max(42, bar().height || 42),
        backgroundColor: colors().surface,
        borderBottomWidth: 1,
        borderColor: colors().border,
        paddingLeft: (bar().left || 0) + 12,
        paddingRight: (bar().right || 0) + 12,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
      }}
    >
      {/* Left spacer balancing right controls */}
      <View style={{ width: 96, flexDirection: "row", alignItems: "center" }} />

      {/* Center Brand */}
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <EchoLogo size={20} />
        <Text style={{ fontSize: 13, fontWeight: "600", color: colors().fg }}>Echo</Text>
      </View>

      {/* Right Controls */}
      <View
        desktop={{ windowDrag: false }}
        style={{
          width: 96,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "flex-end",
          gap: 4,
        }}
      >
        <TitlebarBtn
          testID="top-hud-toggle-btn"
          label="显示或隐藏悬浮字幕"
          active={() => hudVisible()}
          onPress={() => hudVisible.set(!hudVisible())}
        >
          <SvgIcon
            name="captions"
            size={15}
            color={() => (hudVisible() ? colors().fg : colors().muted)}
          />
        </TitlebarBtn>

        <TitlebarBtn
          testID="top-theme-toggle-btn"
          label="切换明暗主题"
          onPress={() => toggleTheme()}
        >
          <SvgIcon
            name={theme() === "dark" ? "sun" : "moon"}
            size={15}
            color={() => colors().muted}
          />
        </TitlebarBtn>

        <TitlebarBtn
          testID="open-settings-btn"
          label="打开设置"
          active={() => settingsOpen()}
          onPress={() => settingsOpen.set(!settingsOpen())}
        >
          <SvgIcon
            name="settings"
            size={15}
            color={() => (settingsOpen() ? colors().fg : colors().muted)}
          />
        </TitlebarBtn>
      </View>
    </View>
  );
}

interface SessionGroup {
  label: string;
  items: SessionSummary[];
}

function groupSessions(list: SessionSummary[]): SessionGroup[] {
  const order: string[] = [];
  const buckets = new Map<string, SessionSummary[]>();
  for (const s of list) {
    const label = formatDateGroup(s.startedAt);
    let arr = buckets.get(label);
    if (!arr) {
      arr = [];
      buckets.set(label, arr);
      order.push(label);
    }
    arr.push(s);
  }
  return order.map((label) => ({ label, items: buckets.get(label)! }));
}

function HighlightedText(props: {
  text: string;
  query: () => string;
  baseColor: () => string;
  fontSize?: number;
  lineHeight?: number;
}) {
  const parts = () => {
    const query = props.query().trim();
    if (!query) return [{ text: props.text, match: false }];
    const lowerText = props.text.toLowerCase();
    const lowerQ = query.toLowerCase();
    const out: Array<{ text: string; match: boolean }> = [];
    let cursor = 0;
    while (cursor < props.text.length) {
      const idx = lowerText.indexOf(lowerQ, cursor);
      if (idx === -1) {
        out.push({ text: props.text.slice(cursor), match: false });
        break;
      }
      if (idx > cursor) {
        out.push({ text: props.text.slice(cursor, idx), match: false });
      }
      out.push({ text: props.text.slice(idx, idx + query.length), match: true });
      cursor = idx + query.length;
    }
    return out;
  };

  return (
    <View selectable>
      <Text
        style={{
          fontSize: props.fontSize ?? 13.5,
          lineHeight: props.lineHeight ?? 21,
          color: props.baseColor(),
        }}
      >
        <Each of={parts()}>
          {(p) =>
            p().match ? (
              <Text style={{ backgroundColor: colors().markBg, color: colors().markFg }}>
                {p().text}
              </Text>
            ) : (
              <Text>{p().text}</Text>
            )
          }
        </Each>
      </Text>
    </View>
  );
}

function Sidebar() {
  const groups = () => groupSessions(sessions());
  const hitMap = () => {
    const map = new Map<string, string>();
    for (const h of searchHits()) {
      if (!map.has(h.sessionId)) {
        map.set(h.sessionId, h.text);
      }
    }
    return map;
  };
  const isRecActive = () => recState() !== "idle";

  return (
    <View
      style={{
        width: 272,
        backgroundColor: colors().surface,
        borderRightWidth: 1,
        borderColor: colors().border,
        padding: 12,
        gap: 10,
      }}
    >
      {/* Search Bar */}
      <View
        style={{
          height: 32,
          borderRadius: 6,
          borderWidth: 1,
          borderColor: colors().border,
          backgroundColor: colors().canvas,
          paddingHorizontal: 9,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
        }}
      >
        <SvgIcon name="search" size={13} color={() => colors().muted} />
        <Input
          testID="search-input"
          ref={(r) => {
            searchInputRef = r;
          }}
          value={searchQuery()}
          placeholder="搜索会话与字幕..."
          onChange={({ value }) => updateSearchQuery(value)}
          style={{
            flex: 1,
            height: 28,
            color: colors().fg,
            fontSize: 12.5,
            backgroundColor: "transparent",
          }}
        />
        <If when={Boolean(searchQuery())}>
          {() => (
            <Button
              testID="search-clear-btn"
              accessibilityLabel="清空搜索"
              onPress={() => updateSearchQuery("")}
              style={{ width: 18, height: 18, alignItems: "center", justifyContent: "center" }}
            >
              <SvgIcon name="close" size={11} color={() => colors().muted} />
            </Button>
          )}
        </If>
      </View>

      {/* Primary Recording Action Row */}
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
        <Button
          testID="record-btn"
          onPress={() => void (isRecActive() ? stopRecording() : startRecording(false))}
          style={{
            flex: 1,
            height: 32,
            borderRadius: 6,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "center",
            gap: 7,
            backgroundColor: isRecActive() ? colors().recSoft : colors().fg,
            borderWidth: isRecActive() ? 1 : 0,
            borderColor: colors().recBorder,
          }}
        >
          <SvgIcon
            name={isRecActive() ? "stop" : "mic"}
            size={13}
            color={() => (isRecActive() ? colors().rec : colors().canvas)}
          />
          <Text
            style={{
              fontSize: 12.5,
              fontWeight: "500",
              color: isRecActive() ? colors().rec : colors().canvas,
            }}
          >
            {isRecActive() ? "停止录音" : "开始录音"}
          </Text>
        </Button>

        <Button
          testID="source-toggle-btn"
          accessibilityLabel="切换采集输入源"
          onPress={() => toggleInputSource()}
          style={{
            height: 32,
            paddingHorizontal: 9,
            borderRadius: 6,
            borderWidth: 1,
            borderColor: colors().border,
            backgroundColor: colors().canvas,
            flexDirection: "row",
            alignItems: "center",
            gap: 5,
          }}
          hoverStyle={{ backgroundColor: colors().surfaceHover }}
        >
          <SvgIcon
            name={inputSource() === "mixed" ? "mixed" : "mic"}
            size={13}
            color={() => colors().muted}
          />
          <Text style={{ fontSize: 11.5, color: colors().muted }}>
            {inputSource() === "mixed" ? "麦 + 系统" : "麦"}
          </Text>
        </Button>
      </View>

      {/* Summary Status */}
      <View style={{ flexDirection: "row", justifyContent: "space-between", paddingHorizontal: 2 }}>
        <Text testID="session-count-label" style={{ fontSize: 11, color: colors().muted }}>
          {searchQuery().trim()
            ? `命中 ${sessions().length} 个会话`
            : `${sessions().length} 个会话`}
        </Text>
        <Text style={{ fontSize: 10.5, color: colors().mutedDim }} class="font-mono">
          ⌘K
        </Text>
      </View>

      {/* Grouped Session List */}
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 12, paddingBottom: 12 }}>
          <Each of={groups()} key={(g) => g.label}>
            {(group) => (
              <View style={{ gap: 4 }}>
                <Text
                  style={{
                    fontSize: 11,
                    fontWeight: "500",
                    color: colors().mutedDim,
                    paddingHorizontal: 6,
                  }}
                >
                  {group().label}
                </Text>
                <Each of={group().items} key={(s) => s.id}>
                  {(sess) => {
                    const selected = () => activeSessionId() === sess().id;
                    const isLive = () => recSessionId() === sess().id && recState() !== "idle";
                    const snippet = () => hitMap().get(sess().id);
                    return (
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 4,
                          borderRadius: 6,
                          backgroundColor: selected() ? colors().surfaceActive : "transparent",
                          borderWidth: 1,
                          borderColor: selected() ? colors().border : "transparent",
                        }}
                      >
                        <Button
                          testID={`session-item-${sess().id}`}
                          onPress={() => void selectSession(sess().id)}
                          style={{
                            flex: 1,
                            paddingHorizontal: 9,
                            paddingVertical: 8,
                            borderRadius: 6,
                            gap: 3,
                            backgroundColor: "transparent",
                          }}
                          hoverStyle={{
                            backgroundColor: selected()
                              ? colors().surfaceActive
                              : colors().surfaceHover,
                          }}
                        >
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                            <If when={isLive()}>
                              {() => (
                                <View
                                  style={{
                                    width: 6,
                                    height: 6,
                                    borderRadius: 999,
                                    backgroundColor: colors().rec,
                                  }}
                                />
                              )}
                            </If>
                            <Text
                              style={{
                                flex: 1,
                                numberOfLines: 1,
                                textOverflow: "ellipsis",
                                fontSize: 12.5,
                                fontWeight: selected() ? "500" : "400",
                                color: selected() ? colors().fg : colors().fgSecondary,
                              }}
                            >
                              {sess().title}
                            </Text>
                          </View>
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              justifyContent: "space-between",
                            }}
                          >
                            <Text style={{ fontSize: 11, color: colors().muted }} class="font-mono">
                              {formatTime(sess().durationMs, false)} · {sess().segmentCount} 句
                            </Text>
                            <If when={sess().bookmarkCount > 0}>
                              {() => (
                                <SvgIcon
                                  name="bookmark"
                                  size={11}
                                  color={() => colors().bookmark}
                                  filled
                                />
                              )}
                            </If>
                          </View>
                          <If when={Boolean(snippet())}>
                            {() => (
                              <Text
                                style={{
                                  numberOfLines: 2,
                                  textOverflow: "ellipsis",
                                  fontSize: 11,
                                  color: colors().muted,
                                  marginTop: 2,
                                }}
                              >
                                {snippet() ?? ""}
                              </Text>
                            )}
                          </If>
                        </Button>
                        <If when={!isLive()}>
                          {() => (
                            <Button
                              testID={`session-delete-${sess().id}`}
                              accessibilityLabel="删除会话"
                              onPress={() => void deleteSessionById(sess().id)}
                              style={{
                                width: 24,
                                height: 24,
                                marginRight: 6,
                                borderRadius: 5,
                                alignItems: "center",
                                justifyContent: "center",
                              }}
                              hoverStyle={{ backgroundColor: colors().recSoft }}
                            >
                              <SvgIcon name="trash" size={12} color={() => colors().mutedDim} />
                            </Button>
                          )}
                        </If>
                      </View>
                    );
                  }}
                </Each>
              </View>
            )}
          </Each>
        </View>
      </Scroll>
    </View>
  );
}

function EmptyWorkspace() {
  return (
    <View
      testID="empty-workspace"
      style={{
        flex: 1,
        alignItems: "center",
        justifyContent: "center",
        padding: 32,
        gap: 14,
      }}
    >
      <EchoLogo size={42} />
      <Text style={{ fontSize: 16, fontWeight: "600", color: colors().fg }}>
        还没有录音会话
      </Text>
      <Text style={{ fontSize: 13, color: colors().muted, textAlign: "center", maxWidth: 360 }}>
        点击左侧或下方的「开始录音」即可实时转写字幕并落盘音频，支持全文检索与波形定位回放。
      </Text>
      <View style={{ flexDirection: "row", gap: 10, marginTop: 4 }}>
        <Button
          testID="empty-record-btn"
          onPress={() => void startRecording(false)}
          style={{
            height: 34,
            paddingHorizontal: 14,
            borderRadius: 6,
            backgroundColor: colors().fg,
            flexDirection: "row",
            alignItems: "center",
            gap: 7,
          }}
        >
          <SvgIcon name="mic" size={14} color={() => colors().canvas} />
          <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors().canvas }}>
            开始录音
          </Text>
        </Button>
      </View>
    </View>
  );
}

function SegmentRow(props: { seg: () => SegmentDto }) {
  const isPlayingRow = () => currentPlayingSegmentId() === props.seg().id;
  const bookmarked = () => props.seg().isBookmarked;

  return (
    <View
      testID={`segment-row-${props.seg().id}`}
      style={{
        flexDirection: "row",
        alignItems: "flex-start",
        gap: 12,
        paddingVertical: 10,
        paddingHorizontal: 14,
        borderLeftWidth: 2,
        borderColor: isPlayingRow() ? colors().rec : "transparent",
        backgroundColor: isPlayingRow() ? colors().recSoft : "transparent",
        borderRadius: 6,
      }}
    >
      {/* Timestamp Seek Trigger */}
      <Button
        testID={`segment-seek-${props.seg().id}`}
        onPress={() => void seekAndPlay(props.seg().startMs)}
        style={{
          minWidth: 52,
          paddingTop: 2,
          alignItems: "flex-start",
        }}
      >
        <Text
          class="tabular-nums font-mono"
          style={{
            fontSize: 11.5,
            color: isPlayingRow() ? colors().rec : colors().muted,
          }}
        >
          {formatTime(props.seg().startMs, false)}
        </Text>
      </Button>

      {/* Content */}
      <View style={{ flex: 1, gap: 4 }}>
        <HighlightedText
          text={props.seg().text}
          query={() => searchQuery()}
          baseColor={() => (isPlayingRow() ? colors().fg : colors().fgSecondary)}
        />
      </View>

      {/* Row Bookmark & Delete Actions */}
      <View style={{ flexDirection: "row", alignItems: "center", gap: 2 }}>
        <Button
          testID={`segment-bookmark-${props.seg().id}`}
          accessibilityLabel="切换书签"
          onPress={() => void toggleSegmentBookmark(props.seg().id)}
          style={{
            width: 26,
            height: 26,
            borderRadius: 5,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: bookmarked() ? colors().bookmarkSoft : "transparent",
          }}
          hoverStyle={{ backgroundColor: colors().surfaceHover }}
        >
          <SvgIcon
            name="bookmark"
            size={13}
            color={() => (bookmarked() ? colors().bookmark : colors().mutedDim)}
            filled={bookmarked()}
          />
        </Button>

        <Button
          testID={`segment-delete-${props.seg().id}`}
          accessibilityLabel="删除录音片段"
          onPress={() => void deleteSegmentById(props.seg().id)}
          style={{
            width: 26,
            height: 26,
            borderRadius: 5,
            alignItems: "center",
            justifyContent: "center",
          }}
          hoverStyle={{ backgroundColor: colors().recSoft }}
        >
          <SvgIcon name="trash" size={13} color={() => colors().mutedDim} />
        </Button>
      </View>
    </View>
  );
}

function SessionWorkspace() {
  const draftTitle = signal("");
  const editingTitle = signal(false);

  const visibleSegments = () => {
    const list = segments();
    const q = searchQuery().trim().toLowerCase();
    return list.filter((s) => {
      if (onlyBookmarked() && !s.isBookmarked) return false;
      if (q && !s.text.toLowerCase().includes(q)) return false;
      return true;
    });
  };

  const session = () => activeSession()!;
  const isThisSessionLive = () => recSessionId() === session().id && recState() !== "idle";

  const commitTitle = () => {
    const trimmed = draftTitle().trim();
    editingTitle.set(false);
    if (trimmed && trimmed !== session().title) {
      void renameActiveSession(trimmed);
    }
  };

  return (
    <View style={{ flex: 1, overflow: "hidden" }}>
      {/* Workspace Header */}
      <View
        style={{
          paddingHorizontal: 22,
          paddingVertical: 14,
          borderBottomWidth: 1,
          borderColor: colors().border,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
        }}
      >
        <View style={{ flex: 1, gap: 4 }}>
          <Input
            testID="session-title-input"
            value={editingTitle() ? draftTitle() : session().title}
            onFocus={() => {
              draftTitle.set(session().title);
              editingTitle.set(true);
            }}
            onChange={({ value }) => draftTitle.set(value)}
            onSubmit={commitTitle}
            onBlur={commitTitle}
            style={{
              height: 30,
              fontSize: 16,
              fontWeight: "600",
              color: colors().fg,
              backgroundColor: "transparent",
              paddingHorizontal: 0,
            }}
          />
          <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
            <Text style={{ fontSize: 11.5, color: colors().muted }}>
              {formatDateLabel(session().startedAt)}
            </Text>
            <Text style={{ fontSize: 11.5, color: colors().muted }} class="font-mono">
              {formatTime(session().durationMs, false)}
            </Text>
            <Text style={{ fontSize: 11.5, color: colors().muted }}>
              {session().segmentCount} 句
            </Text>
            <View
              style={{
                paddingHorizontal: 6,
                paddingVertical: 1,
                borderRadius: 4,
                borderWidth: 1,
                borderColor: colors().border,
                backgroundColor: colors().surface,
              }}
            >
              <Text style={{ fontSize: 10.5, color: colors().muted }} class="font-mono">
                {session().codec.toUpperCase()}
              </Text>
            </View>
          </View>
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Button
            testID="filter-bookmark-btn"
            onPress={() => onlyBookmarked.set(!onlyBookmarked())}
            style={{
              height: 30,
              paddingHorizontal: 10,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: onlyBookmarked() ? colors().bookmarkBorder : colors().border,
              backgroundColor: onlyBookmarked() ? colors().bookmarkSoft : colors().surface,
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
            }}
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon
              name="bookmark"
              size={13}
              color={() => (onlyBookmarked() ? colors().bookmark : colors().muted)}
              filled={onlyBookmarked()}
            />
            <Text
              style={{
                fontSize: 12,
                color: onlyBookmarked() ? colors().bookmark : colors().fgSecondary,
              }}
            >
              只看书签
            </Text>
          </Button>

          <Button
            testID="open-export-btn"
            onPress={() => void openExportModal("md")}
            style={{
              height: 30,
              paddingHorizontal: 10,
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
            <SvgIcon name="export" size={13} color={() => colors().muted} />
            <Text style={{ fontSize: 12, color: colors().fgSecondary }}>导出</Text>
          </Button>

          <Button
            testID="session-more-btn"
            accessibilityLabel="更多会话操作"
            onPress={() => {
              const s = session();
              void Menu.popup([
                {
                  label: "导出 Markdown",
                  onSelect: () => void openExportModal("md"),
                },
                {
                  label: "导出 SRT 字幕",
                  onSelect: () => void openExportModal("srt"),
                },
                { type: "separator" },
                {
                  label: "删除当前会话",
                  destructive: true,
                  onSelect: () => void deleteSessionById(s.id),
                },
              ]);
            }}
            style={{
              width: 30,
              height: 30,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: colors().border,
              backgroundColor: colors().surface,
              alignItems: "center",
              justifyContent: "center",
            }}
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon name="more" size={14} color={() => colors().muted} />
          </Button>
        </View>
      </View>

      {/* Waveform + Audio Transport Bar */}
      <View
        style={{
          paddingHorizontal: 22,
          paddingVertical: 12,
          borderBottomWidth: 1,
          borderColor: colors().border,
          backgroundColor: colors().surface,
          gap: 10,
        }}
      >
        <Waveform />

        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Button
              testID="play-pause-btn"
              accessibilityLabel="播放或暂停"
              onPress={() => void togglePlayPause()}
              style={{
                width: 32,
                height: 28,
                borderRadius: 6,
                backgroundColor: colors().fg,
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              <SvgIcon
                name={isPlaying() ? "pause" : "play"}
                size={13}
                color={() => colors().canvas}
              />
            </Button>

            <Button
              testID="skip-back-btn"
              accessibilityLabel="快退 5 秒"
              onPress={() => void skipBy(-5000)}
              style={{
                height: 28,
                paddingHorizontal: 8,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: colors().border,
                backgroundColor: colors().canvas,
                flexDirection: "row",
                alignItems: "center",
                gap: 4,
              }}
              hoverStyle={{ backgroundColor: colors().surfaceHover }}
            >
              <SvgIcon name="skip-back" size={12} color={() => colors().muted} />
              <Text style={{ fontSize: 11, color: colors().muted }}>5s</Text>
            </Button>

            <Button
              testID="skip-forward-btn"
              accessibilityLabel="快进 5 秒"
              onPress={() => void skipBy(5000)}
              style={{
                height: 28,
                paddingHorizontal: 8,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: colors().border,
                backgroundColor: colors().canvas,
                flexDirection: "row",
                alignItems: "center",
                gap: 4,
              }}
              hoverStyle={{ backgroundColor: colors().surfaceHover }}
            >
              <Text style={{ fontSize: 11, color: colors().muted }}>5s</Text>
              <SvgIcon name="skip-forward" size={12} color={() => colors().muted} />
            </Button>

            <Button
              testID="playback-rate-btn"
              onPress={() => void cyclePlaybackRate()}
              style={{
                height: 28,
                paddingHorizontal: 9,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: colors().border,
                backgroundColor: colors().canvas,
                alignItems: "center",
                justifyContent: "center",
              }}
              hoverStyle={{ backgroundColor: colors().surfaceHover }}
            >
              <Text style={{ fontSize: 11.5, color: colors().fgSecondary }} class="font-mono">
                {playbackRate()}x
              </Text>
            </Button>

            {/* Playback Volume Control */}
            <View
              style={{
                height: 28,
                paddingHorizontal: 8,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: colors().border,
                backgroundColor: colors().canvas,
                flexDirection: "row",
                alignItems: "center",
                gap: 6,
              }}
            >
              <Button
                testID="playback-mute-btn"
                accessibilityLabel="静音或取消静音"
                onPress={() => void togglePlaybackMute()}
                style={{
                  width: 20,
                  height: 20,
                  borderRadius: 4,
                  alignItems: "center",
                  justifyContent: "center",
                }}
                hoverStyle={{ backgroundColor: colors().surfaceHover }}
              >
                <SvgIcon
                  name={playbackMuted() || playbackVolume() === 0 ? "volume-mute" : "volume"}
                  size={13}
                  color={() => (playbackMuted() || playbackVolume() === 0 ? colors().rec : colors().muted)}
                />
              </Button>

              <View style={{ width: 84 }}>
                <Slider
                  testID="playback-volume-slider"
                  accessibilityLabel="播放音量"
                  min={0}
                  max={100}
                  step={5}
                  value={playbackMuted() ? 0 : Math.round(playbackVolume() * 100)}
                  onChange={({ value }) => {
                    const v = Array.isArray(value) ? value[0] : value;
                    void setPlaybackVolume(v / 100);
                  }}
                  trackStyle={{ height: 22, justifyContent: "center" }}
                  indicatorStyle={{
                    height: 4,
                    borderRadius: 999,
                    backgroundColor: colors().surfaceHover,
                  }}
                  rangeStyle={{ borderRadius: 999, backgroundColor: colors().fg }}
                  thumbStyle={{
                    width: 12,
                    height: 12,
                    borderRadius: 999,
                    backgroundColor: colors().fg,
                  }}
                />
              </View>

              <Text
                testID="playback-volume-label"
                class="tabular-nums font-mono"
                style={{ fontSize: 11, color: colors().muted, minWidth: 32, textAlign: "right" }}
              >
                {playbackMuted() ? 0 : Math.round(playbackVolume() * 100)}%
              </Text>
            </View>
          </View>

          <Text
            testID="playback-clock"
            class="tabular-nums font-mono"
            style={{ fontSize: 12, color: colors().muted }}
          >
            {formatTime(currentMs(), true)} / {formatTime(session().durationMs, true)}
          </Text>
        </View>
      </View>

      {/* Scrollable Transcript Stream */}
      <Scroll style={{ flex: 1, backgroundColor: colors().canvas }}>
        <View style={{ padding: 18, gap: 4 }}>
          <Each of={visibleSegments()} key={(s) => s.id}>
            {(seg) => <SegmentRow seg={seg} />}
          </Each>

          <If when={isThisSessionLive() && Boolean(interimText())}>
            {() => (
              <View
                testID="live-interim-row"
                style={{
                  flexDirection: "row",
                  alignItems: "flex-start",
                  gap: 12,
                  paddingVertical: 10,
                  paddingHorizontal: 14,
                  borderLeftWidth: 2,
                  borderColor: effectivePendingColor(),
                  backgroundColor: colors().pendingSoft,
                  borderRadius: 6,
                }}
              >
                <Text
                  class="tabular-nums font-mono"
                  style={{ minWidth: 52, fontSize: 11.5, color: effectivePendingColor() }}
                >
                  {formatTime(interimStartMs(), false)}
                </Text>
                <Text
                  style={{
                    flex: 1,
                    fontSize: 13.5,
                    lineHeight: 21,
                    color: effectivePendingColor(),
                  }}
                >
                  {interimText()}
                </Text>
              </View>
            )}
          </If>

          <If when={visibleSegments().length === 0 && !isThisSessionLive()}>
            {() => (
              <View style={{ paddingVertical: 40, alignItems: "center" }}>
                <Text style={{ fontSize: 13, color: colors().muted }}>
                  {onlyBookmarked()
                    ? "当前会话还没有已加书签的句子。"
                    : searchQuery().trim()
                      ? "当前会话没有匹配的转写句。"
                      : "等待语音转写结果..."}
                </Text>
              </View>
            )}
          </If>
        </View>
      </Scroll>
    </View>
  );
}

export function HistoryWindow() {
  const win = currentWindow();
  // GTK can initially lay out the content using the development host's default viewport.
  const contentSize = () => win?.state()?.contentBounds.size;

  return (
    <View
      testID="history-window-root"
      style={{ ...(contentSize() ?? { flex: 1 }), backgroundColor: colors().canvas, position: "relative" }}
    >
      <CustomTitlebar />

      <If
        when={settingsOpen()}
        else={
          <View style={{ flex: 1, flexDirection: "row", overflow: "hidden" }}>
            <Sidebar />
            <If when={Boolean(activeSession())} else={<EmptyWorkspace />}>
              {() => <SessionWorkspace />}
            </If>
          </View>
        }
      >
        {() => <SettingsView />}
      </If>

      <ExportModal />
      <Toast />
    </View>
  );
}
