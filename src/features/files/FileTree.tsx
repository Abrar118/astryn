import { useState } from "react";
import { ChevronDown, ChevronRight, FileText } from "lucide-react";
import { cn } from "@/lib/utils";
import type { DocNode } from "@/lib/commands";
import { buildDocTree, type DocTreeNode } from "@/features/docs/docTree";

type Props = {
  nodes: DocNode[];
  selected: string | null;
  unsaved: (path: string) => boolean;
  onOpen: (path: string) => void;
};

function Node({ node, depth, ...props }: Omit<Props, "nodes"> & { node: DocTreeNode; depth: number }) {
  const [open, setOpen] = useState(depth === 0 || Boolean(props.selected?.startsWith(`${node.path}/`)));
  const indent = { paddingLeft: `${depth * 12 + 8}px` };
  const row =
    "dash-control flex w-full items-center gap-1.5 rounded-md py-1 pr-2 text-left text-[13px] hover:bg-foreground/[0.06]";

  if (node.kind === "tree") {
    return (
      <li>
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          style={indent}
          className={cn(row, "text-muted-foreground")}
        >
          {open ? <ChevronDown className="size-3.5" aria-hidden /> : <ChevronRight className="size-3.5" aria-hidden />}
          <span className="truncate">{node.name}</span>
        </button>
        {open && (
          <ul>
            {node.children.map((child) => (
              <Node key={child.path} node={child} depth={depth + 1} {...props} />
            ))}
          </ul>
        )}
      </li>
    );
  }

  const current = props.selected === node.path;
  return (
    <li>
      <button
        type="button"
        aria-current={current ? "true" : undefined}
        onClick={() => props.onOpen(node.path)}
        style={indent}
        className={cn(row, current ? "bg-foreground/[0.08] text-foreground" : "text-foreground")}
      >
        <FileText className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
        <span className="truncate">{node.name}</span>
        {props.unsaved(node.path) && (
          <span className="ml-auto shrink-0 text-[11px] text-warning">Unsaved</span>
        )}
      </button>
    </li>
  );
}

export function FileTree({ nodes, ...props }: Props) {
  return (
    <ul aria-label="Files">
      {buildDocTree(nodes).map((node) => (
        <Node key={node.path} node={node} depth={0} {...props} />
      ))}
    </ul>
  );
}
