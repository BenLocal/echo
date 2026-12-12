import { Canvas, computed, signal, Text, View } from "nsh";
import { scrubStep } from "../store/timeline";
import * as app from "../store/app";

const { colors } = app;

export function Waveform() {
  const widthSig = signal(640);
  const hoverRatio = signal<number | null>(null);
  const bookmarkTimes = computed(() => app.segments().filter((s) => s.isBookmarked).map((s) => s.startMs));
  const duration = () => Math.max(1, app.activeSession()?.durationMs ?? 0);
  function pointer(event: "down" | "move" | "up" | "leave", x = NaN) {
    const { held, seek, hover } = scrubStep(app.scrubRatio(), event, x / widthSig());
    hoverRatio.set(hover);
    app.scrubRatio.set(held);
    if (held !== null) app.currentMs.set(Math.round(held * duration()));
    if (seek !== null) void app.seekAndPlay(Math.round(seek * duration()));
  }
  const hoverLeft = () => Math.max(4, Math.min((hoverRatio() ?? 0) * widthSig() - 22, widthSig() - 48));

  return (
    <View
      testID="waveform-timeline"
      onLayout={(e) => {
        if (e.bounds.size.width > 0) widthSig.set(e.bounds.size.width);
      }}
      onTouchStart={(e) => pointer("down", e.locationX)}
      onTouchMove={(e) => pointer("move", e.locationX)}
      onTouchEnd={(e) => pointer("up", e.locationX)}
      onTouchCancel={() => pointer("leave")}
      onMouseMove={(e) => {
        if (app.scrubRatio() === null) pointer("move", e.position.x);
      }}
      onMouseLeave={() => pointer("leave")}
      class="relative h-16 rounded-[6px] bg-primary-foreground border border-border overflow-hidden"
    >
      <Canvas
        class="w-full h-full"
        draw={(cx, { width, height }) => {
          const pal = colors();
          const bars = app.waveformBars();
          const dur = duration();
          const playRatio = Math.min(1, Math.max(0, app.currentMs() / dur));
          const hov = hoverRatio();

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
          for (const startMs of bookmarkTimes()) {
            const bx = Math.min(width - 4, Math.max(4, (startMs / dur) * width));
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

      <If when={(hoverRatio()) !== null}>
        {() => (
          <View
            class="absolute top-1 px-[5px] py-[1px] rounded-[3px] bg-popover border border-border"
            style={{ pointerEvents: "none", left: hoverLeft() }}
          >
            <Text class="tabular-nums text-[10px] text-foreground">
              {app.formatTime((hoverRatio() ?? 0) * duration(), false)}
            </Text>
          </View>
        )}
      </If>
    </View>
  );
}
