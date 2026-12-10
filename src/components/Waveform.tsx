import { Canvas, signal, Text, View } from "nsh";
import {
  activeSession,
  colors,
  currentMs,
  formatTime,
  isScrubbing,
  segments,
  seekAndPlay,
  waveformBars,
} from "../store/app";

export function Waveform() {
  const widthSig = signal(640);
  const hoverRatio = signal<number | null>(null);
  const dragging = signal(false);
  const dragRatio = signal<number | null>(null);

  const ratioFromX = (x: number): number => {
    const w = Math.max(widthSig(), 1);
    return Math.min(1, Math.max(0, x / w));
  };

  const previewAtRatio = (ratio: number) => {
    const sess = activeSession();
    if (!sess) return;
    const dur = Math.max(sess.durationMs, 1000);
    currentMs.set(Math.round(ratio * dur));
  };

  const commitRatio = (ratio: number) => {
    const sess = activeSession();
    if (!sess) return;
    const dur = Math.max(sess.durationMs, 1000);
    void seekAndPlay(Math.round(ratio * dur));
  };

  const hoverTimeText = () => {
    const r = dragRatio() ?? hoverRatio();
    const sess = activeSession();
    if (r === null || !sess) return "00:00";
    const dur = Math.max(sess.durationMs, 1000);
    return formatTime(Math.round(r * dur), false);
  };

  const hoverLeft = () => {
    const r = dragRatio() ?? hoverRatio() ?? 0;
    const w = widthSig();
    return Math.min(Math.max(r * w - 22, 4), Math.max(w - 48, 4));
  };

  return (
    <View
      testID="waveform-timeline"
      onLayout={(e) => {
        if (e.bounds.size.width > 0) widthSig.set(e.bounds.size.width);
      }}
      onPressDown={(e) => {
        const r = ratioFromX(e.position.x);
        dragging.set(true);
        isScrubbing.set(true);
        dragRatio.set(r);
        hoverRatio.set(r);
        previewAtRatio(r);
      }}
      onMouseMove={(e) => {
        const r = ratioFromX(e.position.x);
        hoverRatio.set(r);
        if (dragging() && e.pressedButton === "left") {
          dragRatio.set(r);
          previewAtRatio(r);
        }
      }}
      onPressUp={(e) => {
        if (!dragging()) return;
        const r = ratioFromX(e.position.x);
        dragging.set(false);
        isScrubbing.set(false);
        dragRatio.set(null);
        hoverRatio.set(r);
        commitRatio(r);
      }}
      onMouseLeave={() => {
        hoverRatio.set(null);
        if (dragging()) {
          const r = dragRatio();
          dragging.set(false);
          isScrubbing.set(false);
          dragRatio.set(null);
          if (r !== null) {
            commitRatio(r);
          }
        }
      }}
      style={{
        position: "relative",
        height: 64,
        borderRadius: 6,
        backgroundColor: colors().canvas,
        borderWidth: 1,
        borderColor: colors().border,
        overflow: "hidden",
      }}
    >
      <Canvas
        style={{ width: "100%", height: "100%" }}
        draw={(cx, { width, height }) => {
          const pal = colors();
          const bars = waveformBars();
          const sess = activeSession();
          const segList = segments();
          const dur = Math.max(sess?.durationMs ?? 1000, 1000);
          const playRatio = Math.min(1, Math.max(0, currentMs() / dur));
          const hov = dragRatio() ?? hoverRatio();

          cx.clearRect(0, 0, width, height);

          const count = Math.max(bars.length, 1);
          const step = width / count;
          const barW = Math.max(2, step * 0.56);
          const centerY = height / 2;

          for (let i = 0; i < count; i++) {
            const ratio = i / count;
            const amp = bars[i] ?? 0.12;
            const barH = Math.max(4, amp * (height - 18));
            const x = i * step + (step - barW) / 2;
            const y = centerY - barH / 2;

            if (ratio <= playRatio) {
              cx.fillStyle = pal.wavePlayed;
            } else if (hov !== null && ratio <= hov) {
              cx.fillStyle = pal.waveHover;
            } else {
              cx.fillStyle = pal.waveIdle;
            }
            cx.beginPath();
            cx.roundRect(x, y, barW, barH, 1.5);
            cx.fill();
          }

          // Bookmark dots along top track
          cx.fillStyle = pal.bookmark;
          for (const seg of segList) {
            if (!seg.isBookmarked) continue;
            const bx = Math.min(width - 4, Math.max(4, (seg.startMs / dur) * width));
            cx.beginPath();
            cx.arc(bx, 7, 3, 0, Math.PI * 2);
            cx.fill();
          }

          // Playhead vertical line
          const px = Math.min(width - 1, Math.max(1, playRatio * width));
          cx.fillStyle = pal.rec;
          cx.fillRect(px - 1, 0, 2, height);
        }}
      />

      <If when={(dragRatio() ?? hoverRatio()) !== null}>
        {() => (
          <View
            style={{
              pointerEvents: "none",
              position: "absolute",
              top: 4,
              left: hoverLeft(),
              paddingHorizontal: 5,
              paddingVertical: 1,
              borderRadius: 3,
              backgroundColor: colors().surfaceElevated,
              borderWidth: 1,
              borderColor: colors().border,
            }}
          >
            <Text class="tabular-nums" style={{ fontSize: 10, color: colors().fg }}>
              {hoverTimeText()}
            </Text>
          </View>
        )}
      </If>
    </View>
  );
}
