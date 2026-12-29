import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource-variable/archivo";
import "@fontsource-variable/jetbrains-mono";
import "./styles.css";
import App from "./App";
import { WindowControls } from "./components/WindowControls";
import { isMac } from "./lib/platform";

// The stylesheet needs to know which chrome exists: macOS keeps the native
// traffic lights, Windows and Linux draw their own controls.
document.documentElement.dataset.platform = isMac ? "macos" : "windows";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <WindowControls />
    <App />
  </React.StrictMode>,
);
