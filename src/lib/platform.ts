/**
 * The Windows build hides the native window frame and draws its own controls,
 * the same way the macOS build hides the title. The key users read for
 * shortcuts follows the same split: ⌘ on macOS, Ctrl on Windows.
 */
export const isWindows =
  typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

export const modKey = isWindows ? "Ctrl" : "⌘";
