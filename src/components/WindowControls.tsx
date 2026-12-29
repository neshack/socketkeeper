import { getCurrentWindow } from "@tauri-apps/api/window";
import { isMac } from "../lib/platform";

/**
 * Minimize / maximize / close for the undecorated Windows and Linux windows.
 * Rendered on every screen because there is no native frame to fall back on.
 *
 * In the dev mock (a plain browser) there is no Tauri window: the calls fail
 * and are swallowed so the UI can still be rendered and reviewed.
 */
function call(action: (window: ReturnType<typeof getCurrentWindow>) => Promise<void>) {
  try {
    action(getCurrentWindow()).catch(() => undefined);
  } catch {
    // Not running inside Tauri (mock preview).
  }
}

export function WindowControls() {
  if (isMac) return null;

  return (
    <div className="window-controls">
      <button
        type="button"
        className="window-btn"
        aria-label="Minimizar"
        title="Minimizar"
        onClick={() => call((window) => window.minimize())}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 5h10" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
      <button
        type="button"
        className="window-btn"
        aria-label="Maximizar o restaurar"
        title="Maximizar o restaurar"
        onClick={() => call((window) => window.toggleMaximize())}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <rect
            x="0.5"
            y="0.5"
            width="9"
            height="9"
            fill="none"
            stroke="currentColor"
            strokeWidth="1"
          />
        </svg>
      </button>
      <button
        type="button"
        className="window-btn window-btn-close"
        aria-label="Cerrar"
        title="Cerrar"
        onClick={() => call((window) => window.close())}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="m0 0 10 10M10 0 0 10" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
    </div>
  );
}
