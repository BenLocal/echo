import { platform } from "nsh";

// Display and register the same bindings, including the platform modifier.
function shortcut<T extends string>(label: string, key: T) {
  const mac = platform.os === "macos";
  const names: Record<string, string> = { mod: mac ? "⌘" : "Ctrl", shift: mac ? "⇧" : "Shift", space: "Space" };
  const keys = key.split("+").map(k => names[k] ?? k.toUpperCase());
  return { label, key, keys, hint: keys.join(mac ? "" : "+") };
}

export const shortcuts = {
  search: shortcut("搜索转写内容", "mod+k"),
  record: shortcut("开始 / 停止录音（全局）", "mod+shift+r"),
  pause: shortcut("暂停 / 继续录音（全局）", "mod+shift+p"),
  bookmark: shortcut("当前句打书签（全局）", "mod+shift+b"),
  play: shortcut("播放 / 暂停音频", "space"),
  settings: shortcut("打开设置", "mod+,"),
};
