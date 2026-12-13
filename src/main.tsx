import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { HashRouter } from "react-router-dom";
import App from "./App";
import { initAppearance } from "./lib/appearance";
import { initTheme } from "./lib/theme";
import "./styles/index.css";

initTheme();
initAppearance();

const queryClient = new QueryClient();

// An agent changed data through the MCP server: refetch whatever is on screen.
// Caught: outside a real Tauri webview (plain `vite`) listen() rejects.
void listen("agent-data-changed", () => void queryClient.invalidateQueries()).catch(() => {});

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <HashRouter>
        <App />
      </HashRouter>
    </QueryClientProvider>
  </React.StrictMode>,
);
