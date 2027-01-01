// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { DocNode, DocsSource } from "@/lib/commands";

function source(id: string, name: string): DocsSource {
  const [owner, rest] = id.split("/");
  const [repo, branch] = rest.split("@");
  return {
    id,
    kind: "github",
    name,
    owner,
    repo,
    branch,
    location: null,
    url: `https://github.com/${owner}/${repo}/tree/${branch}`,
    lastSyncedAt: "2026-07-26T10:00:00Z",
    fileCount: 2,
    truncated: false,
    available: true,
  };
}

const CORE = source("acme/core@main", "Core docs");
const DESIGN = source("acme/design@main", "Design system");
const NOTES: DocsSource = {
  ...source("x/notes@main", "Notes"),
  id: "local:/home/me/notes",
  kind: "local",
  owner: null,
  repo: null,
  branch: null,
  url: null,
  location: "/home/me/notes",
};

const state = vi.hoisted(() => ({
  sources: [] as unknown[],
  tokenPresent: true,
  clickupToken: false,
  googleSignedIn: false,
  /** Per-source trees, so we can prove the page reads the source it says it does. */
  trees: {} as Record<string, unknown[]>,
  content: {} as Record<string, string>,
  treeCalls: [] as (string | null)[],
  syncEnabled: [] as boolean[],
  hits: [] as unknown[],
}));

const setActiveView = vi.hoisted(() => vi.fn());
const rescan = vi.hoisted(() => vi.fn());

vi.mock("@/lib/queries", () => ({
  useDocsStatus: () => ({
    data: { tokenPresent: state.tokenPresent, clickupTokenPresent: state.clickupToken, googleSignedIn: state.googleSignedIn, sourceCount: state.sources.length },
  }),
  useDocsSources: () => ({ data: state.sources }),
  useDocsTree: (sourceId: string | null) => {
    state.treeCalls.push(sourceId);
    return { data: sourceId ? state.trees[sourceId] : undefined, isError: false, isFetching: false };
  },
  useDocsRescan: () => rescan,
  useDocsSearch: (text: string) => ({ data: text ? state.hits : undefined, isFetching: false }),
  useDocContent: (sourceId: string | null, path: string | null, enabled = true) => ({
    data: enabled && sourceId && path ? (state.content[`${sourceId}:${path}`] ?? null) : undefined,
    isPending: !enabled,
  }),
  useDocPdf: (sourceId: string | null, path: string | null, enabled: boolean) => ({
    data: enabled && sourceId && path ? new ArrayBuffer(8) : undefined,
    isPending: !enabled,
    isError: false,
  }),
  useDocsSync: (_id: string | null, enabled: boolean) => {
    state.syncEnabled.push(enabled);
    return { isError: false, isFetching: false, refetch: vi.fn() };
  },
}));
const progress = vi.hoisted(() => ({ current: null as null | { phase: "reading" | "embedding"; done: number; total: number } }));
vi.mock("./useDocsProgress", () => ({ useDocsProgress: () => progress.current }));
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ setActiveView }) }));
vi.mock("./DocViewer", async (orig) => ({
  ...(await orig<typeof import("./DocViewer")>()),
  DocViewer: ({ markdown, focusLine }: { markdown: string; focusLine?: number | null }) => (
    <div data-testid="doc" data-line={focusLine ?? ""}>
      {markdown}
    </div>
  ),
}));
vi.mock("./OpenInGoogleDocs", () => ({
  OpenInGoogleDocs: ({ sourceId, path }: { sourceId: string; path: string }) => (
    <button type="button">Open in Google Docs ({sourceId} {path})</button>
  ),
}));
vi.mock("./PdfViewer", () => ({
  default: ({ data }: { data: ArrayBuffer }) => <div data-testid="pdf">{data.byteLength} bytes</div>,
}));

import { DocsPage } from "./DocsPage";
import { ACTIVE_DOCS_SOURCE_KEY, resetActiveSourceCache } from "./activeSource";
import { takeRequestedSection } from "@/features/settings/settingsSection";

function node(path: string): DocNode {
  return { path, name: path, kind: "blob", parentPath: "" };
}

beforeEach(() => {
  localStorage.clear();
  resetActiveSourceCache();
  takeRequestedSection(); // drain any pending deep-link from a previous test
  setActiveView.mockClear();
  rescan.mockClear();
  state.sources = [CORE, DESIGN];
  state.tokenPresent = true;
  state.clickupToken = false;
  state.googleSignedIn = false;
  state.treeCalls = [];
  state.syncEnabled = [];
  state.hits = [];
  state.trees = {
    [CORE.id]: [node("README.md")],
    [DESIGN.id]: [node("README.md")],
  };
  state.content = {
    [`${CORE.id}:README.md`]: "# Core",
    [`${DESIGN.id}:README.md`]: "# Design",
  };
});
afterEach(cleanup);

describe("DocsPage source picker", () => {
  it("titles the header with the active source and lists the rest in the menu", () => {
    render(<DocsPage />);
    // With nothing stored yet it falls back to the first source.
    expect(screen.getByRole("button", { name: /core docs/i })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /core docs/i }));
    expect(screen.getByText("Design system")).toBeTruthy();
    expect(screen.getByText("acme/design · main")).toBeTruthy();
  });

  it("switches the tree to the picked source and remembers the choice", () => {
    render(<DocsPage />);
    expect(screen.getByTestId("doc").textContent).toBe("# Core");

    fireEvent.click(screen.getByRole("button", { name: /core docs/i }));
    fireEvent.click(screen.getByText("Design system"));

    expect(state.treeCalls[state.treeCalls.length - 1]).toBe(DESIGN.id);
    expect(screen.getByTestId("doc").textContent).toBe("# Design");
    // Persisted, so the next Docs tab opens on it too.
    expect(localStorage.getItem(ACTIVE_DOCS_SOURCE_KEY)).toBe(DESIGN.id);
  });

  it("opens on the tab's pinned source rather than the stored default", () => {
    localStorage.setItem(ACTIVE_DOCS_SOURCE_KEY, CORE.id);
    resetActiveSourceCache();
    // A tab opened via "open to the side" stays on the doc's own repo.
    render(<DocsPage docSourceId={DESIGN.id} docPath="README.md" />);
    expect(screen.getByRole("button", { name: /design system/i })).toBeTruthy();
    expect(screen.getByTestId("doc").textContent).toBe("# Design");
  });

  it("falls back to another source when the pinned one was removed", () => {
    // Deleting a source in Settings must not strand an open tab on a dead repo.
    state.sources = [CORE];
    render(<DocsPage docSourceId={DESIGN.id} docPath="README.md" />);
    expect(screen.getByRole("button", { name: /core docs/i })).toBeTruthy();
    // ...and it re-selects the surviving repo's default doc, not the stale path.
    expect(screen.getByTestId("doc").textContent).toBe("# Core");
  });
});

describe("DocsPage empty states", () => {
  it("sends an unconfigured user to the Documentation settings section", () => {
    state.sources = [];
    render(<DocsPage />);
    fireEvent.click(screen.getByRole("button", { name: /add a source/i }));
    expect(setActiveView).toHaveBeenCalledWith("settings");
    expect(takeRequestedSection()).toBe("documentation");
  });

  it("sends a tokenless user with an unsynced repository to the GitHub settings section", () => {
    state.tokenPresent = false;
    state.trees[CORE.id] = [];
    render(<DocsPage />);
    fireEvent.click(screen.getByRole("button", { name: /connect github/i }));
    expect(setActiveView).toHaveBeenCalledWith("settings");
    expect(takeRequestedSection()).toBe("github");
    expect(state.syncEnabled.every((e) => !e)).toBe(true);
  });

  it("explains a repository whose GitHub module is off", () => {
    state.sources = [{ ...CORE, available: false }];
    render(<DocsPage />);
    expect(screen.getByText(/github is turned off/i)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /open modules/i }));
    expect(takeRequestedSection()).toBe("modules");
    expect(state.syncEnabled.every((e) => !e)).toBe(true);
  });
});

describe("DocsPage ClickUp Docs", () => {
  const HANDBOOK: DocsSource = {
    ...source("x/handbook@main", "Handbook"),
    id: "clickup:901/abc-1",
    kind: "clickup",
    owner: null,
    repo: null,
    branch: null,
    location: "901/abc-1",
    url: "https://app.clickup.com/901/v/dc/abc-1",
  };

  it("asks for a ClickUp token, not a GitHub one, before the first sync", () => {
    state.sources = [HANDBOOK];
    state.trees = { [HANDBOOK.id]: [] };
    render(<DocsPage />);
    fireEvent.click(screen.getByRole("button", { name: /connect clickup/i }));
    expect(takeRequestedSection()).toBe("clickup");
    expect(state.syncEnabled.every((e) => !e)).toBe(true);
  });

  it("syncs and reads pages once a ClickUp token is stored", () => {
    state.sources = [HANDBOOK];
    state.clickupToken = true;
    state.tokenPresent = false;
    state.trees = { [HANDBOOK.id]: [{ path: "p1", name: "Overview", kind: "blob", parentPath: "" }] };
    state.content = { [`${HANDBOOK.id}:p1`]: "# Overview" };
    render(<DocsPage />);
    expect(state.syncEnabled.some(Boolean)).toBe(true);
    expect(screen.getByTestId("doc").textContent).toBe("# Overview");
  });
});

describe("DocsPage Google Drive folders", () => {
  const DRIVE: DocsSource = {
    ...source("x/drive@main", "Team handbook"),
    id: "gdrive:folder/F1",
    kind: "gdrive",
    owner: null,
    repo: null,
    branch: null,
    location: "folder/F1",
    url: "https://drive.google.com/drive/folders/F1",
  };

  it("lists a Drive source in the picker with its own detail line", () => {
    state.sources = [CORE, DRIVE];
    render(<DocsPage />);
    fireEvent.click(screen.getByRole("button", { name: /core docs/i }));
    expect(screen.getByText("Team handbook")).toBeTruthy();
    expect(screen.getByText("Google Drive folder")).toBeTruthy();
  });

  it("asks for a Google sign-in before the first sync", () => {
    state.sources = [DRIVE];
    state.trees = { [DRIVE.id]: [] };
    render(<DocsPage />);
    fireEvent.click(screen.getByRole("button", { name: /connect google/i }));
    expect(takeRequestedSection()).toBe("google");
    expect(state.syncEnabled.every((e) => !e)).toBe(true);
  });

  it("reads exported docs once signed in and offers Open in Google Docs", () => {
    state.sources = [DRIVE];
    state.googleSignedIn = true;
    state.tokenPresent = false;
    state.trees = { [DRIVE.id]: [{ path: "F2/d1", name: "Onboarding", kind: "blob", parentPath: "F2" }, { path: "F2", name: "Guides", kind: "tree", parentPath: "" }] };
    state.content = { [`${DRIVE.id}:F2/d1`]: "# Onboarding" };
    render(<DocsPage docSourceId={DRIVE.id} docPath="F2/d1" />);
    expect(state.syncEnabled.some(Boolean)).toBe(true);
    expect(screen.getByTestId("doc").textContent).toBe("# Onboarding");
    expect(screen.getByRole("button", { name: /open in google docs/i })).toBeTruthy();
  });
});

describe("DocsPage local folders", () => {
  beforeEach(() => {
    state.sources = [NOTES];
    state.tokenPresent = false; // a folder needs no GitHub token
    state.trees = {
      [NOTES.id]: [node("README.md"), node("log.txt"), node("spec.pdf")],
    };
    state.content = {
      [`${NOTES.id}:README.md`]: "# Notes",
      [`${NOTES.id}:log.txt`]: "# not a heading",
    };
  });

  it("reads a folder without a GitHub token and rescans it only on request", () => {
    render(<DocsPage />);
    expect(screen.getByTestId("doc").textContent).toBe("# Notes");
    // Opening Docs must not rescan by itself (the tree query scans once).
    expect(state.syncEnabled.every((e) => !e)).toBe(true);
    expect(rescan).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /rescan folder/i }));
    expect(rescan).toHaveBeenCalledWith(NOTES.id);
  });

  it("shows .txt files verbatim instead of parsing markdown", () => {
    render(<DocsPage docSourceId={NOTES.id} docPath="log.txt" />);
    expect(screen.queryByTestId("doc")).toBeNull();
    expect(screen.getByText("# not a heading").tagName).toBe("PRE");
  });

  it("renders PDFs with the PDF viewer", async () => {
    render(<DocsPage docSourceId={NOTES.id} docPath="spec.pdf" />);
    expect((await screen.findByTestId("pdf")).textContent).toBe("8 bytes");
  });

  it("lists the folder path in the source picker", () => {
    state.sources = [NOTES, CORE];
    render(<DocsPage />);
    fireEvent.click(screen.getByRole("button", { name: /notes/i }));
    expect(screen.getByText("/home/me/notes")).toBeTruthy();
  });
});

describe("DocsPage search", () => {
  it("shows how far indexing has got while it runs", () => {
    progress.current = { phase: "reading", done: 5, total: 20 };
    render(<DocsPage />);
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("25");
    cleanup();
    progress.current = null;
    render(<DocsPage />);
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("replaces the tree with matches and opens the clicked file", async () => {
    state.hits = [
      { sourceId: CORE.id, path: "policy.md", title: "policy", headingPath: "Leave", startLine: 3, snippet: "vacation days", more: 1, nameMatch: false },
    ];
    state.content[`${CORE.id}:policy.md`] = "# Policy";
    render(<DocsPage />);
    expect(screen.getByPlaceholderText("Search file names and text…")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Search docs"), { target: { value: "vacation" } });

    fireEvent.click(await screen.findByText("vacation days"));
    expect(screen.getByText("+1 more section")).toBeTruthy();
    expect(screen.getByTestId("doc").textContent).toBe("# Policy");
    expect(screen.getByTestId("doc").getAttribute("data-line")).toBe("3"); // opens at the match
  });

  it("shows the folder path under the title for a file name match", async () => {
    state.hits = [
      { sourceId: CORE.id, path: "finance/annual-report.pdf", title: "annual-report", headingPath: "Ignored", startLine: 1, snippet: "finance", more: 0, nameMatch: true },
    ];
    render(<DocsPage />);
    fireEvent.change(screen.getByLabelText("Search docs"), { target: { value: "annual" } });
    expect(await screen.findByText("annual-report")).toBeTruthy();
    expect(screen.getByText("finance")).toBeTruthy();
    expect(screen.queryByText("Ignored")).toBeNull();
  });

  it("clears the search box from the cross button", () => {
    render(<DocsPage />);
    const box = screen.getByLabelText("Search docs") as HTMLInputElement;
    expect(screen.queryByRole("button", { name: "Clear search" })).toBeNull();
    fireEvent.change(box, { target: { value: "vacation" } });
    fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
    expect(box.value).toBe("");
    expect(screen.queryByRole("button", { name: "Clear search" })).toBeNull();
  });

  it("says so when nothing matches", async () => {
    render(<DocsPage />);
    fireEvent.change(screen.getByLabelText("Search docs"), { target: { value: "zzz" } });
    expect(await screen.findByText("No files or text match.")).toBeTruthy();
  });
});

describe("DocsPage zoom", () => {
  it("zooms only the document pane, within limits, and resets", () => {
    state.content[`${CORE.id}:README.md`] = "# Hi";
    render(<DocsPage />);
    const pane = screen.getByTestId("doc").parentElement as HTMLElement;
    expect(pane.style.zoom).toBe("");
    fireEvent.click(screen.getByRole("button", { name: "Zoom in document" }));
    expect(pane.style.zoom).toBe("1.1");
    expect(screen.getByRole("button", { name: "Reset document zoom" }).textContent).toBe("110%");
    fireEvent.click(screen.getByRole("button", { name: "Reset document zoom" }));
    expect(pane.style.zoom).toBe("");
    for (let i = 0; i < 20; i++) fireEvent.click(screen.getByRole("button", { name: "Zoom out document" }));
    expect(pane.style.zoom).toBe("0.5");
    expect((screen.getByRole("button", { name: "Zoom out document" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
