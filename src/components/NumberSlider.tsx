import { Slider } from "nsh/base";
import { colors } from "../store/app";

export function NumberSlider(props: {
  testID?: string;
  label: string;
  value: number;
  min?: number;
  max?: number;
  step?: number;
  thumb?: number;
  popover?: boolean;
  onChange: (value: number) => void;
  onChangeEnd?: () => void;
}) {
  const thumb = props.thumb ?? 12;
  const popover = props.popover;
  return (
    <Slider
      testID={props.testID}
      accessibilityLabel={props.label}
      class={popover ? "w-29" : ""}
      min={props.min ?? 0}
      max={props.max ?? 100}
      step={props.step ?? 1}
      value={props.value}
      onChange={({ value }) => props.onChange(Array.isArray(value) ? value[0] : value)}
      onChangeEnd={props.onChangeEnd}
      trackStyle={{ height: popover ? 24 : 22, justifyContent: "center", paddingHorizontal: popover ? 6 : 0 }}
      indicatorStyle={{
        height: 4,
        borderRadius: 999,
        backgroundColor: popover ? colors().borderStrong : colors().surfaceHover,
      }}
      rangeStyle={{ borderRadius: 999, backgroundColor: colors().fg }}
      thumbStyle={{ width: thumb, height: thumb, borderRadius: 999, backgroundColor: colors().fg }}
    />
  );
}
