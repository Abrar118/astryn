export type DiffLine = { op: "same" | "add" | "remove"; text: string };
export type PageDiffLine = DiffLine | { op: "gap"; count: number };

const MAX_LCS_CELLS = 1_000_000;
const COLLAPSE_THRESHOLD = 6;
const CONTEXT_LINES = 2;

function splitLines(text: string): string[] {
  return text.length === 0 ? [] : text.split("\n");
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/**
 * Compute a line-by-line diff between `before` and `after` using LCS after
 * trimming common prefix and suffix lines. Falls back to remove-then-add for
 * the remaining lines if the LCS grid would exceed 1,000,000 cells.
 */
export function lineDiff(before: string, after: string): DiffLine[] {
  const oldLines = splitLines(before);
  const newLines = splitLines(after);

  let start = 0;
  while (
    start < oldLines.length &&
    start < newLines.length &&
    oldLines[start] === newLines[start]
  ) {
    start += 1;
  }

  let oldEnd = oldLines.length;
  let newEnd = newLines.length;
  while (
    oldEnd > start &&
    newEnd > start &&
    oldLines[oldEnd - 1] === newLines[newEnd - 1]
  ) {
    oldEnd -= 1;
    newEnd -= 1;
  }

  const out: DiffLine[] = [];
  for (let i = 0; i < start; i += 1) {
    out.push({ op: "same", text: oldLines[i] });
  }

  const remOld = oldLines.slice(start, oldEnd);
  const remNew = newLines.slice(start, newEnd);
  const m = remOld.length;
  const n = remNew.length;

  if (m === 0 || n === 0 || m * n > MAX_LCS_CELLS) {
    for (let i = 0; i < m; i += 1) {
      out.push({ op: "remove", text: remOld[i] });
    }
    for (let j = 0; j < n; j += 1) {
      out.push({ op: "add", text: remNew[j] });
    }
  } else {
    const cols = n + 1;
    const dp = new Int32Array((m + 1) * cols);

    for (let i = m - 1; i >= 0; i -= 1) {
      const rowOffset = i * cols;
      const nextRowOffset = (i + 1) * cols;
      const lineA = remOld[i];
      for (let j = n - 1; j >= 0; j -= 1) {
        if (lineA === remNew[j]) {
          dp[rowOffset + j] = dp[nextRowOffset + j + 1] + 1;
        } else {
          const down = dp[nextRowOffset + j];
          const right = dp[rowOffset + j + 1];
          dp[rowOffset + j] = down >= right ? down : right;
        }
      }
    }

    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (remOld[i] === remNew[j]) {
        out.push({ op: "same", text: remOld[i] });
        i += 1;
        j += 1;
      } else if (dp[(i + 1) * cols + j] >= dp[i * cols + j + 1]) {
        out.push({ op: "remove", text: remOld[i] });
        i += 1;
      } else {
        out.push({ op: "add", text: remNew[j] });
        j += 1;
      }
    }
    while (i < m) {
      out.push({ op: "remove", text: remOld[i] });
      i += 1;
    }
    while (j < n) {
      out.push({ op: "add", text: remNew[j] });
      j += 1;
    }
  }

  for (let i = oldEnd; i < oldLines.length; i += 1) {
    out.push({ op: "same", text: oldLines[i] });
  }

  return out;
}

function collapseUnchanged(diff: DiffLine[]): PageDiffLine[] {
  const result: PageDiffLine[] = [];
  let idx = 0;

  while (idx < diff.length) {
    if (diff[idx].op !== "same") {
      result.push(diff[idx]);
      idx += 1;
      continue;
    }

    const runStart = idx;
    while (idx < diff.length && diff[idx].op === "same") {
      idx += 1;
    }
    const runLen = idx - runStart;

    if (runLen <= COLLAPSE_THRESHOLD) {
      for (let k = runStart; k < idx; k += 1) {
        result.push(diff[k]);
      }
      continue;
    }

    const hasPrevChange = runStart > 0;
    const hasNextChange = idx < diff.length;
    const keepStart = hasPrevChange ? CONTEXT_LINES : 0;
    const keepEnd = hasNextChange ? CONTEXT_LINES : 0;

    for (let k = 0; k < keepStart; k += 1) {
      result.push(diff[runStart + k]);
    }
    result.push({ op: "gap", count: runLen - keepStart - keepEnd });
    for (let k = idx - keepEnd; k < idx; k += 1) {
      result.push(diff[k]);
    }
  }

  return result;
}

/**
 * Parse a `save_knowledge_page` approval payload into a renderable diff.
 * Returns `null` if the payload is malformed.
 */
export function pageChange(
  payload: string,
): { path: string; isNew: boolean; lines: PageDiffLine[] } | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(payload);
  } catch {
    return null;
  }

  if (!isPlainObject(parsed)) {
    return null;
  }

  const { path, content, before } = parsed;
  if (typeof path !== "string" || typeof content !== "string") {
    return null;
  }
  if (before !== null && typeof before !== "string") {
    return null;
  }

  if (before === null) {
    return {
      path,
      isNew: true,
      lines: splitLines(content).map((text) => ({ op: "add", text })),
    };
  }

  return {
    path,
    isNew: false,
    lines: collapseUnchanged(lineDiff(before, content)),
  };
}
