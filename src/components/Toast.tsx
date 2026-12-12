import { Text, View } from "nsh";
import { colors, toastMessage } from "../store/app";

export function Toast() {
  return (
    <If when={Boolean(toastMessage())}>
      {() => (
        <View
          class="absolute top-12 left-0 right-0 items-center"
          style={{ pointerEvents: "none", zIndex: 80 }}
        >
          <View
            testID="toast-pill"
            class="bg-popover border px-3 py-1.5 rounded-[6px]"
            style={{ borderColor: colors().borderStrong }}
          >
            <Text class="text-[12px] text-foreground">{toastMessage() ?? ""}</Text>
          </View>
        </View>
      )}
    </If>
  );
}
