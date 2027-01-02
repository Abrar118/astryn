import { describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ render: vi.fn(), rendered: vi.fn(), initialize: vi.fn() }));
vi.mock("mermaid", () => ({ default: { render: mocks.render, initialize: mocks.initialize } }));
vi.mock("@/lib/commands", () => ({ mermaidRendered: mocks.rendered }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

import { drawMermaid } from "./MermaidRenderer";

describe("drawMermaid", () => {
  it("sends back the SVG drawn without HTML labels, or null when it can't draw", async () => {
    mocks.render.mockResolvedValueOnce({ svg: "<svg/>" });
    await drawMermaid(1, "flowchart TD; a-->b");
    expect(mocks.render.mock.calls[0][1]).toContain('"htmlLabels": false');
    expect(mocks.rendered).toHaveBeenLastCalledWith(1, "<svg/>");

    mocks.render.mockRejectedValueOnce(new Error("parse error"));
    await drawMermaid(2, "nonsense");
    expect(mocks.rendered).toHaveBeenLastCalledWith(2, null);
  });
});
