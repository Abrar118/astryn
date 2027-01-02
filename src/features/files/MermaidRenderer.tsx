import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { mermaidRendered } from "@/lib/commands";

// Plain SVG text instead of HTML labels, so the diagram also converts to PNG.
const SETTINGS = '%%{init: {"htmlLabels": false, "flowchart": {"htmlLabels": false}, "theme": "neutral"}}%%\n';

export async function drawMermaid(id: number, code: string): Promise<void> {
  let svg: string | null = null;
  try {
    const mermaid = (await import("mermaid")).default;
    mermaid.initialize({ startOnLoad: false, securityLevel: "strict" });
    svg = (await mermaid.render(`mermaid-file-${id}`, SETTINGS + code)).svg;
  } catch {
    svg = null;
  }
  await mermaidRendered(id, svg);
}

/** Draws the diagrams the assistant asks for while it works on files. */
export function MermaidRenderer() {
  useEffect(() => {
    const stop = listen<{ id: number; code: string }>("files-render-mermaid", (event) => {
      void drawMermaid(event.payload.id, event.payload.code).catch(() => {});
    });
    return () => {
      void stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);
  return null;
}
