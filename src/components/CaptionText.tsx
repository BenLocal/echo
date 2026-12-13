import { Text } from "nsh";
import * as app from "../store/app";
import { HUD_FONT_SIZES } from "../store/theme";

const fontSize = () => HUD_FONT_SIZES[app.hudSize()];
export const captionLineHeight = () => fontSize() * 1.45;

export function CaptionText(props: {
  testID: string;
  captions: () => { final: string; pending: string };
  onHeight?: (height: number) => void;
}) {
  return (
    <Text
      testID={props.testID}
      onLayout={({ bounds }) => props.onHeight?.(bounds.size.height)}
      class="shrink-0"
      style={{ fontSize: fontSize(), lineHeight: captionLineHeight(), color: app.effectiveFinalColor(), userSelect: "text" }}
    >
      {props.captions().final}
      {props.captions().final && props.captions().pending ? " " : ""}
      <Text style={{ color: app.effectivePendingColor() }}>{props.captions().pending}</Text>
    </Text>
  );
}
