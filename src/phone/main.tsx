import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./phone.css";
import { App } from "./App";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}

if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("/sw.js").catch(() => {
    // Ignore registration errors when service workers are unavailable.
  });
}
