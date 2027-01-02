// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { TextEditor } from "./TextEditor";

afterEach(cleanup);

describe("TextEditor", () => {
  it("shows the text, including Bangla, and follows a new value", () => {
    const onChange = vi.fn();
    const props = { view: "markdown" as const, label: "Text of a.md", onChange, onSave: () => {} };
    const { rerender } = render(<TextEditor value={"# আমার\nনোট"} {...props} />);
    expect(screen.getByLabelText("Text of a.md").textContent).toContain("আমার");

    rerender(<TextEditor value={"reloaded"} {...props} />);

    expect(screen.getByLabelText("Text of a.md").textContent).toBe("reloaded");
  });

  it("opens a LaTeX file", () => {
    render(<TextEditor value={"\\section{A} % note"} view="latex" label="t" onChange={() => {}} onSave={() => {}} />);
    expect(screen.getByLabelText("t").textContent).toContain("\\section{A}");
  });
});
