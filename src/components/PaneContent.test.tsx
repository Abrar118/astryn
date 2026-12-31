// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import type { ModuleId, ScreenSwitch } from "@/lib/commands";

const state = vi.hoisted(() => ({
  active: new Set<ModuleId>(),
  disabledScreens: [] as ScreenSwitch[],
  docsRendered: vi.fn(),
}));

vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({
    isActive: (id: ModuleId) => state.active.has(id),
    disabledScreens: state.disabledScreens,
    hasCapability: () => false,
    ready: true,
  }),
}));

vi.mock("@/features/docs/DocsPage", () => ({
  DocsPage: () => {
    state.docsRendered();
    return <div>docs-screen</div>;
  },
}));
vi.mock("@/features/prs/PrsPage", () => ({
  PrsPage: ({ host }: { host?: { id: string } }) => <div>prs:{host?.id ?? "github"}</div>,
}));
vi.mock("@/features/prs/bitbucketHost", () => ({
  BITBUCKET_HOST: { id: "bitbucket" },
}));
vi.mock("@/features/prs/gitlabHost", () => ({
  GITLAB_HOST: { id: "gitlab" },
}));

import { PaneContent } from "./PaneContent";

afterEach(() => {
  cleanup();
  state.active = new Set();
  state.disabledScreens = [];
  state.docsRendered.mockReset();
});

describe("PaneContent", () => {
  it("never renders a view whose owner module is inactive", async () => {
    render(<PaneContent tab={{ id: "t1", view: "docs" }} />);
    expect(screen.getByRole("status")).toHaveAttribute("aria-busy", "true");
    await Promise.resolve();
    expect(state.docsRendered).not.toHaveBeenCalled();
    expect(screen.queryByText("docs-screen")).toBeNull();
  });

  it("lazily renders each PR host only for its own view", async () => {
    state.active = new Set(["github", "bitbucket", "gitlab"]);

    const { rerender } = render(<PaneContent tab={{ id: "t1", view: "prs" }} />);
    expect(await screen.findByText("prs:github")).toBeTruthy();

    rerender(<PaneContent tab={{ id: "t2", view: "bitbucket-prs" }} />);
    expect(await screen.findByText("prs:bitbucket")).toBeTruthy();

    rerender(<PaneContent tab={{ id: "t3", view: "gitlab-mrs" }} />);
    expect(await screen.findByText("prs:gitlab")).toBeTruthy();
  });
});
