/** One entry per file type the Files screen opens; mirrors `src-tauri/src/files/kinds.rs`. */
export type FileView = "markdown" | "latex" | "text" | "pdf" | "office" | "image";

const KINDS: { view: FileView; endings: string[]; create: boolean }[] = [
  { view: "markdown", endings: ["md", "markdown"], create: true },
  { view: "latex", endings: ["tex", "bib", "sty", "cls"], create: true },
  { view: "text", endings: ["txt", "csv", "json", "yaml", "yml", "toml", "xml"], create: true },
  { view: "pdf", endings: ["pdf"], create: false },
  { view: "office", endings: ["docx", "pptx"], create: false },
  { view: "image", endings: ["png", "jpg", "jpeg", "svg"], create: false },
];

export function fileView(path: string): FileView | null {
  const dot = path.lastIndexOf(".");
  if (dot < 0) return null;
  const ending = path.slice(dot + 1).toLowerCase();
  return KINDS.find((k) => k.endings.includes(ending))?.view ?? null;
}
