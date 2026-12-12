import { FileStack, FolderClosed, GitBranch } from "lucide-react";
import { GoogleDriveIcon } from "@/components/BrandIcons";
import type { DocsSourceKind } from "@/lib/commands";

const ICONS = { github: GitBranch, local: FolderClosed, clickup: FileStack, gdrive: GoogleDriveIcon } as const;

/** Small glyph telling repositories, local folders, ClickUp Docs and Google Drive folders apart. */
export function SourceKindIcon({ kind, className }: { kind: DocsSourceKind; className?: string }) {
  const Icon = ICONS[kind];
  return <Icon className={className} aria-hidden />;
}
