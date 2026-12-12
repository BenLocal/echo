import { Scroll, Text, View } from "nsh";
import { Button, Dialog } from "nsh/base";
import * as app from "../store/app";
import { SvgIcon } from "./Icons";

const { colors } = app;

const FORMAT_TABS: readonly { id: app.ExportFormat; label: string }[] = [
  { id: "md", label: "MD" },
  { id: "srt", label: "SRT" },
  { id: "txt", label: "TXT" },
];

export function ExportModal() {
  return (
    <Dialog
      testID="export-modal"
      open={app.exportOpen()}
      onOpenChange={({ open }) => app.exportOpen.set(open)}
      closeOnEscape
      closeOnBackdropPress
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.56)" }}
      class="w-140 bg-popover border border-border rounded-[10px] overflow-hidden"
      style={{ maxWidth: "92%" }}
    >
      <View>
        {/* Header */}
        <View
          class="flex-row items-center justify-between px-4 py-[11px] border-b border-border"
        >
          <Text class="text-[13px] font-semibold text-foreground">
            导出字幕
          </Text>
          <Button
            testID="close-export-btn"
            accessibilityLabel="关闭导出窗口"
            onPress={() => app.exportOpen.set(false)}
            class="w-6 h-6 rounded-[6px] items-center justify-center"
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon name="close" size={14} color={() => colors().muted} />
          </Button>
        </View>

        {/* Format Tabs */}
        <View
          class="flex-row gap-1 px-4 pt-2 border-b border-border"
        >
          <Each of={FORMAT_TABS}>
            {(tab) => {
              const isActive = () => app.exportFormat() === tab().id;
              return (
                <Button
                  testID={`export-tab-${tab().id}`}
                  onPress={() => {
                    app.exportFormat.set(tab().id);
                    void app.refreshExportPreview();
                  }}
                  class="px-3 pt-1.5 pb-2"
                  style={{ borderBottomWidth: 2, borderColor: isActive() ? colors().fg : "transparent" }}
                >
                  <Text
                    class="text-[12px]"
                    style={{ fontWeight: isActive() ? "500" : "400", color: isActive() ? colors().fg : colors().muted }}
                  >
                    {tab().label}
                  </Text>
                </Button>
              );
            }}
          </Each>
        </View>

        {/* Preview Body */}
        <View class="p-4">
          <Scroll
            class="h-60 bg-primary-foreground border border-border rounded-[6px]"
            contentStyle={{ padding: 12 }}
          >
            <View selectable>
              <Text
                testID="export-preview-text"
                class="font-mono text-[11.5px] leading-[18px]"
                style={{ color: colors().fgSecondary }}
              >
                {app.exportPreview().content}
              </Text>
            </View>
          </Scroll>
        </View>

        {/* Footer */}
        <View
          class="flex-row items-center justify-between px-4 py-2.5 border-t border-border"
        >
          <Text
            testID="export-stats"
            class="tabular-nums font-mono text-[11px] text-muted-foreground"
          >
            {`${app.exportPreview().segmentCount} 句 / ${app.exportPreview().charCount} 字`}
          </Text>

          <View class="flex-row gap-2">
            <Button
              testID="copy-export-btn"
              onPress={() => void app.copyExportContent()}
              class="h-6.5 px-2.5 rounded-[6px] border border-border bg-card flex-row items-center gap-1.5"
              hoverStyle={{ backgroundColor: colors().surfaceHover }}
            >
              <SvgIcon name="copy" size={12} color={() => colors().fg} />
              <Text class="text-[11px] font-medium text-foreground">
                复制
              </Text>
            </Button>

            <Button
              testID="download-export-btn"
              onPress={() => void app.saveExportWithDialog()}
              class="h-6.5 px-2.5 rounded-[6px] border border-foreground bg-foreground flex-row items-center gap-1.5"
              activeStyle={{ opacity: 0.85 }}
            >
              <SvgIcon name="download" size={12} color={() => colors().canvas} />
              <Text class="text-[11px] font-medium text-primary-foreground">
                导出文件
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
