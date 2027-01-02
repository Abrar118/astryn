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
  listFileEdits: vi.fn(),
  acceptFileEdits: vi.fn(),
  undoFileEdits: vi.fn(),
  listFileNotes: vi.fn(),
  addFileNote: vi.fn(),
  setFileNoteDone: vi.fn(),
  deleteFileNote: vi.fn(),
  buildLatex: vi.fn(),
  readFileImage: vi.fn(),
  previewFile: vi.fn(),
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
  commands.listFileEdits.mockResolvedValue(null);
  commands.listFileNotes.mockResolvedValue([]);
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

  it("keeps typing when the file changed underneath, and saves it over the new version", async () => {
    renderPage();
    const editor = await openFile();
    fireEvent.change(editor, { target: { value: "my typing" } });
    commands.fileFingerprint.mockResolvedValue("theirs");
    // The disk is checked every two seconds.
    fireEvent.click(await screen.findByRole("button", { name: "Keep my text" }, { timeout: 4_000 }));
    expect(editor.value).toBe("my typing");

    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(commands.saveFileText).toHaveBeenCalledWith(1, "a.md", "my typing", "theirs"));
  }, 10_000);

  it("offers accept and undo for the assistant's changes", async () => {
    commands.listFileEdits.mockResolvedValue({ original: "# Old", count: 2, created: false });
    commands.undoFileEdits.mockResolvedValue(false);
    commands.acceptFileEdits.mockResolvedValue(undefined);
    renderPage();
    await openFile();
    await screen.findByText("Astryn made 2 changes. The marks show them.");

    fireEvent.click(screen.getByRole("button", { name: "Undo last" }));
    await waitFor(() => expect(commands.undoFileEdits).toHaveBeenCalledWith(1, "a.md", false));
    await waitFor(() => expect(screen.getByRole("button", { name: "Accept" })).toHaveProperty("disabled", false));

    commands.listFileEdits.mockResolvedValue(null);
    fireEvent.click(screen.getByRole("button", { name: "Accept" }));
    await waitFor(() => expect(commands.acceptFileEdits).toHaveBeenCalledWith(1, "a.md"));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Accept" })).toBeNull());
  });

  it("builds a .tex file and asks before replacing a PDF it didn't make", async () => {
    commands.listFiles.mockResolvedValue({
      nodes: [{ path: "p.tex", name: "p.tex", kind: "blob", parentPath: "" }],
      truncated: false,
    });
    commands.buildLatex
      .mockResolvedValueOnce({ status: "needsConfirm", pdf: "p.pdf" })
      .mockResolvedValueOnce({ status: "failed", errors: "! Undefined control sequence." });
    renderPage();
    fireEvent.click(await screen.findByRole("button", { name: /p\.tex/ }));
    await screen.findByLabelText("Text of p.tex");

    fireEvent.click(screen.getByRole("button", { name: "Build" }));
    fireEvent.click(await screen.findByRole("button", { name: "Replace it" }));

    expect(await screen.findByText("! Undefined control sequence.")).toBeTruthy();
    expect(commands.buildLatex.mock.calls).toEqual([
      [1, "p.tex", false],
      [1, "p.tex", true],
    ]);
  });

  it("shows a deck with undo, and previews it only when asked", async () => {
    commands.listFiles.mockResolvedValue({
      nodes: [{ path: "talk.pptx", name: "talk.pptx", kind: "blob", parentPath: "" }],
      truncated: false,
    });
    commands.listFileEdits.mockResolvedValue({ original: null, count: 1, created: true });
    commands.previewFile.mockRejectedValue("Docker isn't running. Start it, then try again.");
    renderPage();
    fireEvent.click(await screen.findByRole("button", { name: /talk\.pptx/ }));

    await screen.findByText("Astryn made this file.");
    expect(screen.getByRole("button", { name: "Undo" })).toBeTruthy();
    expect(commands.previewFile).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    expect(await screen.findByText(/Docker isn't running/)).toBeTruthy();
  });

  it("asks for a folder when none is picked", async () => {
    commands.listFileFolders.mockResolvedValue([]);
    commands.addFileFolder.mockResolvedValue(null);
    renderPage();

    fireEvent.click(await screen.findByRole("button", { name: "Add folder" }));

    await waitFor(() => expect(commands.addFileFolder).toHaveBeenCalled());
  });
});
