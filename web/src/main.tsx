import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
// Self-hosted brand fonts (bundled at build time, airgap-safe at runtime).
// Two identities, one per theme:
//   Light "Fetch"   → Outfit (display) + Space Mono (data)
//   Dark  "Sentinel"→ Archivo (display) + JetBrains Mono (data)
import "@fontsource-variable/outfit";
import "@fontsource/space-mono/400.css";
import "@fontsource/space-mono/700.css";
import "@fontsource-variable/archivo";
import "@fontsource-variable/jetbrains-mono";
import "./lib/i18n"; // initialise i18next before render
import "./index.css";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
