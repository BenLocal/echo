import { Text, View } from "nsh";
import { colors, toastMessage } from "../store/app";

export function Toast() {
  return (
    <If when={Boolean(toastMessage())}>
      {() => (
        <View
          style={{
            pointerEvents: "none",
            position: "absolute",
            top: 48,
            left: 0,
            right: 0,
            alignItems: "center",
            zIndex: 80,
          }}
        >
          <View
            testID="toast-pill"
            style={{
              backgroundColor: colors().surfaceElevated,
              borderWidth: 1,
              borderColor: colors().borderStrong,
              paddingHorizontal: 12,
              paddingVertical: 6,
              borderRadius: 6,
            }}
          >
            <Text style={{ fontSize: 12, color: colors().fg }}>{toastMessage() ?? ""}</Text>
          </View>
        </View>
      )}
    </If>
  );
}
