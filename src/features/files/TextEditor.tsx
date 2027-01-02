import { useEffect, useRef } from "react";
import { EditorState, Compartment } from "@codemirror/state";
import { EditorView, drawSelection, highlightActiveLine, keymap, lineNumbers } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { HighlightStyle, StreamLanguage, syntaxHighlighting } from "@codemirror/language";
import { markdown } from "@codemirror/lang-markdown";
import { unifiedMergeView } from "@codemirror/merge";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { tags } from "@lezer/highlight";
import type { FileView } from "./kinds";

// Theme tokens only, so both themes keep their contrast.
const colours = HighlightStyle.define([
  { tag: tags.heading, color: "var(--primary-text)", fontWeight: "650" },
  { tag: [tags.keyword, tags.tagName, tags.processingInstruction], color: "var(--primary-text)" },
  { tag: [tags.link, tags.url], color: "var(--primary-text)", textDecoration: "underline" },
  { tag: tags.comment, color: "var(--muted-foreground)", fontStyle: "italic" },
  { tag: tags.strong, fontWeight: "700" },
  { tag: tags.emphasis, fontStyle: "italic" },
]);

const theme = EditorView.theme({
  "&": { height: "100%", color: "var(--foreground)", backgroundColor: "transparent", fontSize: "13px" },
  "&.cm-focused": { outline: "2px solid var(--ring)", outlineOffset: "-2px" },
  ".cm-scroller": { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", lineHeight: "1.6" },
  ".cm-content": { caretColor: "var(--foreground)" },
  ".cm-cursor": { borderLeftColor: "var(--foreground)" },
  ".cm-gutters": { backgroundColor: "transparent", color: "var(--muted-foreground)", border: "none" },
  ".cm-activeLine": { backgroundColor: "color-mix(in oklab, var(--foreground) 4%, transparent)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground": {
    backgroundColor: "color-mix(in oklab, var(--primary) 30%, transparent)",
  },
  ".cm-panels": { backgroundColor: "var(--muted)", color: "var(--foreground)" },
});

function language(view: FileView) {
  if (view === "markdown") return markdown();
  if (view === "latex") return StreamLanguage.define(stex);
  return [];
}

type Props = {
  value: string;
  view: FileView;
  readOnly?: boolean;
  label: string;
  onChange: (value: string) => void;
  onSave: () => void;
  /** The text to compare with; changes since then are marked. */
  original?: string | null;
  /** The highlighted text, or "" when nothing is highlighted. */
  onSelect?: (text: string) => void;
};

/** A CodeMirror editor. Remount it (with `key`) to open another file. */
const compare = (original: string | null) =>
  original === null ? [] : unifiedMergeView({ original, mergeControls: false });

export function TextEditor({
  value,
  view,
  readOnly = false,
  label,
  original = null,
  onChange,
  onSave,
  onSelect,
}: Props) {
  const holder = useRef<HTMLDivElement>(null);
  const editor = useRef<EditorView | null>(null);
  const locked = useRef(new Compartment());
  const marks = useRef(new Compartment());
  const handlers = useRef({ onChange, onSave, onSelect });
  handlers.current = { onChange, onSave, onSelect };

  useEffect(() => {
    const created = new EditorView({
      parent: holder.current!,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          history(),
          drawSelection(),
          highlightActiveLine(),
          highlightSelectionMatches(),
          search({ top: true }),
          keymap.of([
            { key: "Mod-s", preventDefault: true, run: () => (handlers.current.onSave(), true) },
            ...searchKeymap,
            ...historyKeymap,
            ...defaultKeymap,
            indentWithTab,
          ]),
          language(view),
          syntaxHighlighting(colours),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({ "aria-label": label }),
          locked.current.of([EditorState.readOnly.of(readOnly)]),
          marks.current.of(compare(original)),
          theme,
          EditorView.updateListener.of((update) => {
            if (update.docChanged) handlers.current.onChange(update.state.doc.toString());
            if (update.selectionSet || update.docChanged) {
              const { from, to } = update.state.selection.main;
              handlers.current.onSelect?.(update.state.sliceDoc(from, to));
            }
          }),
        ],
      }),
    });
    editor.current = created;
    return () => {
      created.destroy();
      editor.current = null;
    };
    // The text, language and label are those of the file this editor was mounted for.
  }, []);

  // A reload or an edit from outside replaces the text.
  useEffect(() => {
    const current = editor.current;
    if (current && current.state.doc.toString() !== value) {
      current.dispatch({ changes: { from: 0, to: current.state.doc.length, insert: value } });
    }
  }, [value]);

  useEffect(() => {
    editor.current?.dispatch({ effects: locked.current.reconfigure([EditorState.readOnly.of(readOnly)]) });
  }, [readOnly]);

  useEffect(() => {
    editor.current?.dispatch({ effects: marks.current.reconfigure(compare(original)) });
  }, [original]);

  return <div ref={holder} className="min-h-0 flex-1 overflow-hidden" />;
}
