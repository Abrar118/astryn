// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const commands = vi.hoisted(() => ({
  listFileFolders: vi.fn(),
  addFileFolder: vi.fn(),
  removeFileFolder: vi.fn(),
  listFiles: vi.fn(),
  readFileText: vi.fn(),
  readFilePdf: vi.fn(),
  fileFingerprint: vi.fn(),
  saveFileText: vi.fn(),
  errorText: (err: unknown) => String(err),
}));
const toastError = vi.hoisted(() => vi.fn());

vi.mock("@/lib/commands", () => commands);
vi.mock("goey-toast", () => ({ gooeyToast: { error: toastError, success: vi.fn() } }));
// CodeMirror needs a real layout; a textarea stands in for it.
vi.mock("./TextEditor", () => ({
  TextEditor: ({ value, label, onChange }: { value: string; label: string; onChange: (v: string) => void }) => (
    <textarea aria-label={label} value={value} onChange={(e) => onChange(e.target.value)} />
  ),
}));

import { FilesPage } from "./FilesPage";
import { draftKey, lastOpen, setDraft } from "./drafts";

const NODES = [{ path: "a.md", name: "a.md", kind: "blob", parentPath: "" }];

function renderPage() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <FilesPage />
    </QueryClientProvider>,
  );
}

async function openFile() {
  fireEvent.click(await screen.findByRole("button", { name: /a\.md/ }));
  return (await screen.findByLabelText("Text of a.md")) as HTMLTextAreaElement;
}

beforeEach(() => {
  lastOpen.folderId = null;
  lastOpen.path = null;
  setDraft(draftKey(1, "a.md"), null);
  commands.listFileFolders.mockResolvedValue([{ id: 1, path: "/home/me/notes", addedAt: "" }]);
  commands.listFiles.mockResolvedValue({ nodes: NODES, truncated: false });
  commands.readFileText.mockResolvedValue({ content: "# Hi", fingerprint: "v1", readOnly: null });
  commands.fileFingerprint.mockResolvedValue("v1");
  commands.saveFileText.mockResolvedValue("v2");
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("FilesPage", () => {
  it("opens a file, edits it and saves against the version it read", async () => {
    renderPage();
    const editor = await openFile();
    const save = screen.getByRole("button", { name: "Save" });
    expect(save).toHaveProperty("disabled", true);

    fireEvent.change(editor, { target: { value: "# Hello" } });
    commands.fileFingerprint.mockResolvedValue("v2");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(commands.saveFileText).toHaveBeenCalledWith(1, "a.md", "# Hello", "v1"));
    await waitFor(() => expect(screen.getByRole("button", { name: "Save" })).toHaveProperty("disabled", true));
  });

  it("says when the file changed on disk and does not save over it", async () => {
    commands.fileFingerprint.mockResolvedValue("other");
    renderPage();
    const editor = await openFile();

    await screen.findByText(/This file changed on disk/);
    fireEvent.change(editor, { target: { value: "mine" } });

    expect(screen.getByRole("button", { name: "Save" })).toHaveProperty("disabled", true);
    await screen.findByText(/Reloading drops your unsaved edits/);
    commands.readFileText.mockResolvedValue({ content: "theirs", fingerprint: "other", readOnly: null });
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    await waitFor(() => expect(editor.value).toBe("theirs"));
    expect(commands.saveFileText).not.toHaveBeenCalled();
  });

  it("asks for a folder when none is picked", async () => {
    commands.listFileFolders.mockResolvedValue([]);
    commands.addFileFolder.mockResolvedValue(null);
    renderPage();

    fireEvent.click(await screen.findByRole("button", { name: "Add folder" }));

    await waitFor(() => expect(commands.addFileFolder).toHaveBeenCalled());
  });
});
