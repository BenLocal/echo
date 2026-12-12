import { List, Text, View, computed, signal, type InputRef } from "nsh";
import { shortcuts } from "../shortcuts";
import { NumberSlider } from "../components/NumberSlider";
import { Button, Input } from "nsh/base";
import { Menu, currentWindow } from "nsh/desktop";
import type { SegmentDto } from "echo-native";
import { ExportModal } from "../components/ExportModal";
import { EchoLogo, SvgIcon, type IconName } from "../components/Icons";
import { Toast } from "../components/Toast";
import { Waveform } from "../components/Waveform";
import * as app from "../store/app";
import { literalPattern } from "../store/timeline";
import { SettingsView } from "./SettingsView";

const { colors } = app;

let searchInputRef: InputRef | undefined;

export function focusSearchInput(): void {
  app.settingsOpen.set(false);
  searchInputRef?.focus();
}

function TitlebarBtn(props: {
  testID?: string;
  label: string;
  active?: () => boolean;
  onPress: () => void;
  icon: IconName;
}) {
  return (
    <Button
      testID={props.testID}
      accessibilityLabel={props.label}
      onPress={props.onPress}
      class="w-7 h-7 rounded-[6px] items-center justify-center"
      style={{ backgroundColor: props.active?.() ? colors().surfaceHover : "transparent" }}
      hoverStyle={{ backgroundColor: colors().surfaceHover }}
    >
      <SvgIcon name={props.icon} size={15} color={() => props.active?.() ? colors().fg : colors().muted} />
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
      class="bg-card border-b border-border flex-row items-center justify-between"
      style={{
        height: Math.max(42, bar().height || 42),
        paddingLeft: (bar().left || 0) + 12,
        paddingRight: (bar().right || 0) + 12,
      }}
    >
      {/* Left spacer balancing right controls */}
      <View class="w-24 flex-row items-center" />

      {/* Center Brand */}
      <View class="flex-row items-center gap-2">
        <EchoLogo size={20} />
        <Text class="text-[13px] font-semibold text-foreground">Echo</Text>
      </View>

      {/* Right Controls */}
      <View
        desktop={{ windowDrag: false }}
        class="w-24 flex-row items-center justify-end gap-1"
      >
        <TitlebarBtn
          testID="top-hud-toggle-btn" label="显示或隐藏悬浮字幕"
          icon="captions" active={app.hudVisible}
          onPress={() => app.hudVisible.set(!app.hudVisible())}
        />
        <TitlebarBtn
          testID="top-theme-toggle-btn" label="切换明暗主题"
          icon={app.theme() === "dark" ? "sun" : "moon"} onPress={app.toggleTheme}
        />
        <TitlebarBtn
          testID="open-settings-btn" label="打开设置"
          icon="settings" active={app.settingsOpen}
          onPress={() => app.settingsOpen.set(!app.settingsOpen())}
        />
      </View>
    </View>
  );
}

const queryPattern = computed(() => literalPattern(app.matchedQuery()));

function HighlightedText(props: { text: string; baseColor: () => string }) {
  const parts = () => {
    const pattern = queryPattern();
    return pattern ? props.text.split(pattern) : [props.text];
  };
  return (
    <View selectable>
      <Text class="text-[13.5px] leading-[21px]" style={{ color: props.baseColor() }}>
        <Each of={parts()}>
          {(part, index) => index() % 2 ? (
            <Text style={{ backgroundColor: colors().markBg, color: colors().markFg }}>{part()}</Text>
          ) : (
            <Text>{part()}</Text>
          )}
        </Each>
      </Text>
    </View>
  );
}

function Sidebar() {
  const isRecActive = () => app.recState() !== "idle" && !app.saving();

  return (
    <View
      class="w-68 bg-card border-r border-border p-3 gap-2.5"
    >
      {/* Search Bar */}
      <View
        class="h-8 rounded-[6px] border border-border bg-primary-foreground px-[9px] flex-row items-center gap-[7px]"
      >
        <SvgIcon name="search" size={13} color={() => colors().muted} />
        <Input
          testID="search-input"
          ref={(r) => {
            searchInputRef = r;
          }}
          value={app.searchQuery()}
          placeholder="搜索会话与字幕..."
          onChange={({ value }) => app.updateSearchQuery(value)}
          class="flex-1 h-7 text-foreground text-[12.5px] bg-transparent"
        />
        <If when={Boolean(app.searchQuery())}>
          {() => (
            <Button
              testID="search-clear-btn"
              accessibilityLabel="清空搜索"
              onPress={() => app.updateSearchQuery("")}
              class="w-4.5 h-4.5 items-center justify-center"
            >
              <SvgIcon name="close" size={11} color={() => colors().muted} />
            </Button>
          )}
        </If>
      </View>

      {/* Primary Recording Action Row */}
      <View class="flex-row items-center gap-1.5">
        <Button
          testID="record-btn" disabled={app.saving()}
          onPress={() => void (isRecActive() ? app.stopRecording() : app.startRecording(false))}
          class="flex-1 h-8 rounded-[6px] flex-row items-center justify-center gap-[7px]"
          style={{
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
            class="text-[12.5px] font-medium"
            style={{ color: isRecActive() ? colors().rec : colors().canvas }}
          >
            {app.saving() ? "保存中…" : isRecActive() ? "停止录音" : "开始录音"}
          </Text>
        </Button>

        <Button
          testID="source-toggle-btn"
          accessibilityLabel="切换采集输入源"
          onPress={() => app.toggleInputSource()}
          class="h-8 px-[9px] rounded-[6px] border border-border bg-primary-foreground flex-row items-center gap-[5px]"
          hoverStyle={{ backgroundColor: colors().surfaceHover }}
        >
          <SvgIcon
            name={app.inputSource() === "mixed" ? "mixed" : "mic"}
            size={13}
            color={() => colors().muted}
          />
          <Text class="text-[11.5px] text-muted-foreground">
            {app.inputSource() === "mixed" ? "麦 + 系统" : "麦"}
          </Text>
        </Button>
      </View>

      {/* Summary Status */}
      <View class="flex-row justify-between px-0.5">
        <Text testID="session-count-label" class="text-[11px] text-muted-foreground">
          {app.matchedQuery()
            ? `命中 ${app.sessions().length} 个会话`
            : `${app.sessions().length} 个会话`}
        </Text>
        <Text style={{ color: colors().mutedDim }} class="font-mono text-[10.5px]">
          {shortcuts.search.hint}
        </Text>
      </View>

      <List
        testID="session-list" class="flex-1"
        contentStyle={{ gap: 4, paddingBottom: 12 }}
        each={app.sessions()} estimatedItemSize={56}
        keyExtractor={(s) => s.id}
      >
        {(sess, index) => {
          const selected = () => app.activeSessionId() === sess().id;
          const isLive = () => app.recSessionId() === sess().id && app.recState() !== "idle";
          const snippet = () => app.snippets().get(sess().id);
          const group = () => app.formatDateGroup(sess().startedAt);
          const firstInGroup = () => {
            const prev = app.sessions()[index() - 1];
            return !prev || group() !== app.formatDateGroup(prev.startedAt);
          };
          return (
            <View class="gap-1">
              <If when={firstInGroup()}>
                {() => (
                  <Text
                    class="text-[11px] font-medium px-1.5"
                    style={{ color: colors().mutedDim, marginTop: index() ? 8 : 0 }}
                  >
                    {group()}
                  </Text>
                )}
              </If>
              <View
                class="flex-row items-center gap-1 rounded-[6px] border"
                style={{
                  backgroundColor: selected() ? colors().surfaceActive : "transparent",
                  borderColor: selected() ? colors().border : "transparent",
                }}
              >
                <Button
                  testID={`session-item-${sess().id}`}
                  onPress={() => void app.selectSession(sess().id)}
                  class="flex-1 px-[9px] py-2 rounded-[6px] gap-[3px] bg-transparent"
                  hoverStyle={{
                    backgroundColor: selected()
                      ? colors().surfaceActive
                      : colors().surfaceHover,
                  }}
                >
                  <View class="flex-row items-center gap-1.5">
                    <If when={isLive() && !app.saving()}>
                      {() => (
                        <View
                          class="w-1.5 h-1.5 rounded-full bg-destructive"
                        />
                      )}
                    </If>
                    <Text
                      class="flex-1 text-[12.5px]"
                      style={{
                        numberOfLines: 1,
                        textOverflow: "ellipsis",
                        fontWeight: selected() ? "500" : "400",
                        color: selected() ? colors().fg : colors().fgSecondary,
                      }}
                    >
                      {sess().title}
                    </Text>
                  </View>
                  <View
                    class="flex-row items-center justify-between"
                  >
                    <Text class="font-mono text-[11px] text-muted-foreground">
                      {app.formatTime(sess().durationMs, false)} · {sess().segmentCount} 句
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
                        class="text-[11px] text-muted-foreground mt-0.5"
                        style={{ numberOfLines: 2, textOverflow: "ellipsis" }}
                      >
                        {snippet() ?? ""}
                      </Text>
                    )}
                  </If>
                </Button>
                <If when={app.transcribing().includes(sess().id)}>
                  {() => <Text class="text-[11px] text-muted-foreground mr-1.5">转写中</Text>}
                </If>
                <If when={!isLive() && !app.transcribing().includes(sess().id)}>
                  {() => (
                    <Button
                      testID={`session-delete-${sess().id}`}
                      accessibilityLabel="删除会话"
                      onPress={() => void app.deleteSessionById(sess().id)}
                      class="w-6 h-6 mr-1.5 rounded-[5px] items-center justify-center"
                      hoverStyle={{ backgroundColor: colors().recSoft }}
                    >
                      <SvgIcon name="trash" size={12} color={() => colors().mutedDim} />
                    </Button>
                  )}
                </If>
              </View>
            </View>
          );
        }}
      </List>
    </View>
  );
}

function EmptyWorkspace() {
  return (
    <View
      testID="empty-workspace"
      class="flex-1 items-center justify-center p-8 gap-3.5"
    >
      <EchoLogo size={42} />
      <Text class="text-[16px] font-semibold text-foreground">
        还没有录音会话
      </Text>
      <Text class="text-[13px] text-muted-foreground text-center max-w-90">
        点击左侧或下方的「开始录音」即可实时转写字幕并落盘音频，支持全文检索与波形定位回放。
      </Text>
      <View class="flex-row gap-2.5 mt-1">
        <Button
          testID="empty-record-btn" disabled={app.recState() !== "idle"}
          onPress={() => void app.startRecording(false)}
          class="h-8.5 px-3.5 rounded-[6px] bg-foreground flex-row items-center gap-[7px]"
        >
          <SvgIcon name="mic" size={14} color={() => colors().canvas} />
          <Text class="text-[12.5px] font-medium text-primary-foreground">
            开始录音
          </Text>
        </Button>
      </View>
    </View>
  );
}

function SegmentRow(props: { seg: () => SegmentDto }) {
  const isPlayingRow = () => app.currentPlayingSegmentId() === props.seg().id;
  const bookmarked = () => props.seg().isBookmarked;

  return (
    <View
      testID={`segment-row-${props.seg().id}`}
      class="flex-row items-start gap-3 py-2.5 px-3.5 rounded-[6px]"
      style={{
        borderLeftWidth: 2,
        borderColor: isPlayingRow() ? colors().rec : "transparent",
        backgroundColor: isPlayingRow() ? colors().recSoft : "transparent",
      }}
    >
      {/* Timestamp Seek Trigger */}
      <Button
        testID={`segment-seek-${props.seg().id}`}
        onPress={() => void app.seekAndPlay(props.seg().startMs)}
        class="min-w-13 pt-0.5 items-start"
      >
        <Text
          class="tabular-nums font-mono text-[11.5px]"
          style={{ color: isPlayingRow() ? colors().rec : colors().muted }}
        >
          {app.formatTime(props.seg().startMs, false)}
        </Text>
      </Button>

      {/* Content */}
      <View class="flex-1 gap-1">
        <HighlightedText
          text={props.seg().text}
          baseColor={() => (isPlayingRow() ? colors().fg : colors().fgSecondary)}
        />
      </View>

      {/* Row Bookmark & Delete Actions */}
      <View class="flex-row items-center gap-0.5">
        <Button
          testID={`segment-bookmark-${props.seg().id}`}
          accessibilityLabel="切换书签"
          onPress={() => void app.toggleSegmentBookmark(props.seg().id)}
          class="w-6.5 h-6.5 rounded-[5px] items-center justify-center"
          style={{ backgroundColor: bookmarked() ? colors().bookmarkSoft : "transparent" }}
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
          onPress={() => void app.deleteSegmentById(props.seg().id)}
          class="w-6.5 h-6.5 rounded-[5px] items-center justify-center"
          hoverStyle={{ backgroundColor: colors().recSoft }}
        >
          <SvgIcon name="trash" size={13} color={() => colors().mutedDim} />
        </Button>
      </View>
    </View>
  );
}

function SessionWorkspace() {
  const volumePercent = () => Math.round(app.playbackVolume() * 100);
  const draftTitle = signal("");
  const editingTitle = signal(false);

  const visibleSegments = computed(() => {
    const list = app.segments();
    const q = queryPattern();
    const marked = app.onlyBookmarked();
    if (!q && !marked) return list;
    return list.filter((s) => (!marked || s.isBookmarked) && (!q || q.test(s.text)));
  });

  const session = () => app.activeSession()!;
  const isThisSessionLive = () => app.recSessionId() === session().id && app.recState() !== "idle";

  const commitTitle = () => {
    const trimmed = draftTitle().trim();
    editingTitle.set(false);
    if (trimmed && trimmed !== session().title) {
      void app.renameActiveSession(trimmed);
    }
  };

  return (
    <View class="flex-1 overflow-hidden">
      {/* Workspace Header */}
      <View
        class="px-5.5 py-3.5 border-b border-border flex-row items-center justify-between gap-3"
      >
        <View class="flex-1 gap-1">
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
            class="h-7.5 text-[16px] font-semibold text-foreground bg-transparent px-0"
          />
          <View class="flex-row items-center gap-2.5">
            <Text class="text-[11.5px] text-muted-foreground">
              {app.formatDateLabel(session().startedAt)}
            </Text>
            <Text class="font-mono text-[11.5px] text-muted-foreground">
              {app.formatTime(session().durationMs, false)}
            </Text>
            <Text class="text-[11.5px] text-muted-foreground">
              {session().segmentCount} 句
            </Text>
            <View
              class="px-1.5 py-[1px] rounded-[4px] border border-border bg-card"
            >
              <Text class="font-mono text-[10.5px] text-muted-foreground">
                {session().codec.toUpperCase()}
              </Text>
            </View>
          </View>
        </View>

        <View class="flex-row items-center gap-1.5">
          <Button
            testID="filter-bookmark-btn"
            onPress={() => app.onlyBookmarked.set(!app.onlyBookmarked())}
            class="h-7.5 px-2.5 rounded-[6px] border flex-row items-center gap-1.5"
            style={{
              borderColor: app.onlyBookmarked() ? colors().bookmarkBorder : colors().border,
              backgroundColor: app.onlyBookmarked() ? colors().bookmarkSoft : colors().surface,
            }}
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon
              name="bookmark"
              size={13}
              color={() => (app.onlyBookmarked() ? colors().bookmark : colors().muted)}
              filled={app.onlyBookmarked()}
            />
            <Text
              class="text-[12px]"
              style={{ color: app.onlyBookmarked() ? colors().bookmark : colors().fgSecondary }}
            >
              只看书签
            </Text>
          </Button>

          <Button
            testID="open-export-btn"
            onPress={() => void app.openExportModal("md")}
            class="h-7.5 px-2.5 rounded-[6px] border border-border bg-card flex-row items-center gap-1.5"
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon name="export" size={13} color={() => colors().muted} />
            <Text class="text-[12px]" style={{ color: colors().fgSecondary }}>导出</Text>
          </Button>

          <Button
            testID="session-more-btn"
            accessibilityLabel="更多会话操作"
            onPress={() => {
              const s = session();
              void Menu.popup([
                {
                  label: "导出 Markdown",
                  onSelect: () => void app.openExportModal("md"),
                },
                {
                  label: "导出 SRT 字幕",
                  onSelect: () => void app.openExportModal("srt"),
                },
                { type: "separator" },
                {
                  label: "删除当前会话",
                  destructive: true,
                  onSelect: () => void app.deleteSessionById(s.id),
                },
              ]);
            }}
            class="w-7.5 h-7.5 rounded-[6px] border border-border bg-card items-center justify-center"
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon name="more" size={14} color={() => colors().muted} />
          </Button>
        </View>
      </View>

      {/* Waveform + Audio Transport Bar */}
      <View
        class="px-5.5 py-3 border-b border-border bg-card gap-2.5"
      >
        <Waveform />

        <View
          class="flex-row items-center justify-between"
        >
          <View class="flex-row items-center gap-1.5">
            <Button
              testID="play-pause-btn"
              accessibilityLabel="播放或暂停"
              onPress={() => void app.togglePlayPause()}
              class="w-8 h-7 rounded-[6px] bg-foreground items-center justify-center"
            >
              <SvgIcon
                name={app.isPlaying() ? "pause" : "play"}
                size={13}
                color={() => colors().canvas}
              />
            </Button>

            <Button
              testID="skip-back-btn"
              accessibilityLabel="快退 5 秒"
              onPress={() => void app.skipBy(-5000)}
              class="h-7 px-2 rounded-[6px] border border-border bg-primary-foreground flex-row items-center gap-1"
              hoverStyle={{ backgroundColor: colors().surfaceHover }}
            >
              <SvgIcon name="skip-back" size={12} color={() => colors().muted} />
              <Text class="text-[11px] text-muted-foreground">5s</Text>
            </Button>

            <Button
              testID="skip-forward-btn"
              accessibilityLabel="快进 5 秒"
              onPress={() => void app.skipBy(5000)}
              class="h-7 px-2 rounded-[6px] border border-border bg-primary-foreground flex-row items-center gap-1"
              hoverStyle={{ backgroundColor: colors().surfaceHover }}
            >
              <Text class="text-[11px] text-muted-foreground">5s</Text>
              <SvgIcon name="skip-forward" size={12} color={() => colors().muted} />
            </Button>

            <Button
              testID="playback-rate-btn"
              onPress={() => void app.cyclePlaybackRate()}
              class="h-7 px-[9px] rounded-[6px] border border-border bg-primary-foreground items-center justify-center"
              hoverStyle={{ backgroundColor: colors().surfaceHover }}
            >
              <Text style={{ color: colors().fgSecondary }} class="font-mono text-[11.5px]">
                {app.playbackRate()}x
              </Text>
            </Button>

            {/* Playback Volume Control */}
            <View
              class="h-7 px-2 rounded-[6px] border border-border bg-primary-foreground flex-row items-center gap-1.5"
            >
              <Button
                testID="playback-mute-btn"
                accessibilityLabel="静音或取消静音"
                onPress={() => void app.togglePlaybackMute()}
                class="w-5 h-5 rounded-[4px] items-center justify-center"
                hoverStyle={{ backgroundColor: colors().surfaceHover }}
              >
                <SvgIcon
                  name={app.playbackMuted() ? "volume-mute" : "volume"}
                  size={13}
                  color={() => (app.playbackMuted() ? colors().rec : colors().muted)}
                />
              </Button>

              <View class="w-21">
                <NumberSlider
                  testID="playback-volume-slider" label="播放音量" step={5}
                  value={volumePercent()}
                  onChange={(v) => void app.setPlaybackVolume(v / 100)}
                />
              </View>

              <Text
                testID="playback-volume-label"
                class="tabular-nums font-mono text-[11px] text-muted-foreground min-w-8 text-right"
              >
                {volumePercent()}%
              </Text>
            </View>
          </View>

          <Text
            testID="playback-clock"
            class="tabular-nums font-mono text-[12px] text-muted-foreground"
          >
            {app.formatTime(app.currentMs(), true)} / {app.formatTime(session().durationMs, true)}
          </Text>
        </View>
      </View>

      <List
        testID="transcript-list"
        class="flex-1 bg-primary-foreground"
        contentStyle={{ padding: 18, gap: 4 }}
        each={visibleSegments()}
        estimatedItemSize={41}
        keyExtractor={(seg) => String(seg.id)}
        footer={() => (
          <If when={app.transcriptSessionId() === session().id && Boolean(app.interimText())}>
            {() => (
              <View
                testID="live-interim-row"
                class="flex-row items-start gap-3 py-2.5 px-3.5 rounded-[6px]"
                style={{
                  borderLeftWidth: 2,
                  borderColor: app.effectivePendingColor(),
                  backgroundColor: colors().pendingSoft,
                }}
              >
                <Text
                  class="tabular-nums font-mono min-w-13 text-[11.5px]"
                  style={{ color: app.effectivePendingColor() }}
                >
                  {app.formatTime(app.interimStartMs(), false)}
                </Text>
                <Text
                  class="flex-1 text-[13.5px] leading-[21px]" style={{ color: app.effectivePendingColor() }}
                >
                  {app.interimText()}
                </Text>
              </View>
            )}
          </If>
        )}
        empty={() => (
          <If when={!isThisSessionLive()}>
            {() => (
              <View class="py-10 items-center">
                <Text class="text-[13px] text-muted-foreground">
                  {app.onlyBookmarked()
                    ? "当前会话还没有已加书签的句子。"
                    : app.matchedQuery()
                      ? "当前会话没有匹配的转写句。"
                      : "等待语音转写结果..."}
                </Text>
              </View>
            )}
          </If>
        )}
      >
        {(seg) => <SegmentRow seg={seg} />}
      </List>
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
        when={app.settingsOpen()}
        else={
          <View class="flex-1 flex-row overflow-hidden">
            <Sidebar />
            <If when={Boolean(app.activeSession())} else={<EmptyWorkspace />}>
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
