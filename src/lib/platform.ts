/**
 * macOS keeps the native traffic lights and uses ⌘ for shortcuts. Windows and
 * Linux hide the native frame and draw in-app window controls, using Ctrl.
 */
export const isMac =
  typeof navigator !== "undefined" && /Mac|iPhone|iPad/i.test(navigator.userAgent);

export const isWindows =
  typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

export const isLinux =
  typeof navigator !== "undefined" && !isMac && !isWindows;

export const modKey = isMac ? "⌘" : "Ctrl";
