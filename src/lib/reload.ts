/** Reload the webview (wrapped so jsdom tests can spy on it without redefining window.location). */
export function reloadWebview(): void {
  window.location.reload();
}
