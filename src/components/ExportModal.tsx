import { Scroll, Text, View } from "nsh";
import { Button, Dialog } from "nsh/base";
import {
  colors,
  copyExportContent,
  exportFormat,
  exportOpen,
  exportPreview,
  refreshExportPreview,
  saveExportWithDialog,
  type ExportFormat,
} from "../store/app";
import { SvgIcon } from "./Icons";

const FORMAT_TABS: readonly { id: ExportFormat; label: string }[] = [
  { id: "md", label: "MD" },
  { id: "srt", label: "SRT" },
  { id: "txt", label: "TXT" },
];

export function ExportModal() {
  return (
    <Dialog
      testID="export-modal"
      open={exportOpen()}
      onOpenChange={({ open }) => exportOpen.set(open)}
      closeOnEscape
      closeOnBackdropPress
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.56)" }}
      style={{
        width: 560,
        maxWidth: "92%",
        backgroundColor: colors().surfaceElevated,
        borderWidth: 1,
        borderColor: colors().border,
        borderRadius: 10,
        overflow: "hidden",
      }}
    >
      <View>
        {/* Header */}
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: 16,
            paddingVertical: 11,
            borderBottomWidth: 1,
            borderColor: colors().border,
          }}
        >
          <Text style={{ fontSize: 13, fontWeight: "600", color: colors().fg }}>
            导出字幕
          </Text>
          <Button
            testID="close-export-btn"
            accessibilityLabel="关闭导出窗口"
            onPress={() => exportOpen.set(false)}
            style={{
              width: 24,
              height: 24,
              borderRadius: 6,
              alignItems: "center",
              justifyContent: "center",
            }}
            hoverStyle={{ backgroundColor: colors().surfaceHover }}
          >
            <SvgIcon name="close" size={14} color={() => colors().muted} />
          </Button>
        </View>

        {/* Format Tabs */}
        <View
          style={{
            flexDirection: "row",
            gap: 4,
            paddingHorizontal: 16,
            paddingTop: 8,
            borderBottomWidth: 1,
            borderColor: colors().border,
          }}
        >
          <Each of={FORMAT_TABS}>
            {(tab) => {
              const isActive = () => exportFormat() === tab().id;
              return (
                <Button
                  testID={`export-tab-${tab().id}`}
                  onPress={() => {
                    exportFormat.set(tab().id);
                    void refreshExportPreview();
                  }}
                  style={{
                    paddingHorizontal: 12,
                    paddingTop: 6,
                    paddingBottom: 8,
                    borderBottomWidth: 2,
                    borderColor: isActive() ? colors().fg : "transparent",
                  }}
                >
                  <Text
                    style={{
                      fontSize: 12,
                      fontWeight: isActive() ? "500" : "400",
                      color: isActive() ? colors().fg : colors().muted,
                    }}
                  >
                    {tab().label}
                  </Text>
                </Button>
              );
            }}
          </Each>
        </View>

        {/* Preview Body */}
        <View style={{ padding: 16 }}>
          <Scroll
            style={{
              height: 240,
              backgroundColor: colors().canvas,
              borderWidth: 1,
              borderColor: colors().border,
              borderRadius: 6,
            }}
            contentStyle={{ padding: 12 }}
          >
            <View selectable>
              <Text
                testID="export-preview-text"
                class="font-mono"
                style={{
                  fontSize: 11.5,
                  lineHeight: 18,
                  color: colors().fgSecondary,
                }}
              >
                {exportPreview().content}
              </Text>
            </View>
          </Scroll>
        </View>

        {/* Footer */}
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: 16,
            paddingVertical: 10,
            borderTopWidth: 1,
            borderColor: colors().border,
          }}
        >
          <Text
            testID="export-stats"
            class="tabular-nums font-mono"
            style={{ fontSize: 11, color: colors().muted }}
          >
            {`${exportPreview().segmentCount} 句 / ${exportPreview().charCount} 字`}
          </Text>

          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button
              testID="copy-export-btn"
              onPress={() => void copyExportContent()}
              style={{
                height: 26,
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
              <SvgIcon name="copy" size={12} color={() => colors().fg} />
              <Text style={{ fontSize: 11, fontWeight: "500", color: colors().fg }}>
                复制
              </Text>
            </Button>

            <Button
              testID="download-export-btn"
              onPress={() => void saveExportWithDialog()}
              style={{
                height: 26,
                paddingHorizontal: 10,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: colors().fg,
                backgroundColor: colors().fg,
                flexDirection: "row",
                alignItems: "center",
                gap: 6,
              }}
              activeStyle={{ opacity: 0.85 }}
            >
              <SvgIcon name="download" size={12} color={() => colors().canvas} />
              <Text style={{ fontSize: 11, fontWeight: "500", color: colors().canvas }}>
                导出文件
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
