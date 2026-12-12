// Minimal non-rendering NSH bindings for store.mjs. No hardware, files or credentials.
import { registerHooks } from "node:module";

export function signal(value) {
  return Object.assign(() => value, {
    set(next) { value = next; },
    update(change) { value = change(value); },
  });
}
export const computed = read => read;
export const EchoNative = {};
export const Clipboard = {};
export const Application = {};
export const isAvailable = true;
export function setColorScheme() {}

registerHooks({
  resolve(name, context, next) {
    if (["nsh", "nsh/desktop", "echo-native"].includes(name))
      return { shortCircuit: true, url: import.meta.url };
    return next(["./theme", "./timeline"].includes(name) ? name + ".ts" : name, context);
  },
});
