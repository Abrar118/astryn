import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const ROOT = process.cwd();
const SRC_DIR = path.join(ROOT, "src");
const PHONE_DIR = path.join(SRC_DIR, "phone");

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walk(full));
    } else {
      out.push(full);
    }
  }
  return out;
}

function extractImportSpecifiers(source: string): string[] {
  const specs: string[] = [];
  const patterns = [
    /\b(?:import|export)\s+(?:[^"'`]*?\s+from\s+)?["']([^"']+)["']/g,
    /\bimport\s*\(\s*["']([^"']+)["']\s*\)/g,
    /\brequire\s*\(\s*["']([^"']+)["']\s*\)/g,
  ];
  for (const re of patterns) {
    for (const match of source.matchAll(re)) {
      specs.push(match[1]);
    }
  }
  return specs;
}

function pointsIntoPhone(filePath: string, spec: string): boolean {
  if (spec === "@/phone" || spec.startsWith("@/phone/")) {
    return true;
  }
  if (!spec.startsWith(".")) {
    return false;
  }
  const resolved = path.resolve(path.dirname(filePath), spec);
  return resolved === PHONE_DIR || resolved.startsWith(PHONE_DIR + path.sep);
}

describe("phone isolation", () => {
  it("nothing outside src/phone imports from src/phone", () => {
    const offenders: string[] = [];
    for (const file of walk(SRC_DIR)) {
      if (file.startsWith(PHONE_DIR + path.sep)) {
        continue;
      }
      if (!/\.[cm]?[jt]sx?$/.test(file)) {
        continue;
      }
      const source = fs.readFileSync(file, "utf8");
      for (const spec of extractImportSpecifiers(source)) {
        if (pointsIntoPhone(file, spec)) {
          offenders.push(`${path.relative(ROOT, file)} -> ${spec}`);
        }
      }
    }

    const desktopHtml = fs.readFileSync(path.join(ROOT, "index.html"), "utf8");
    expect(desktopHtml).not.toMatch(/src\/phone/);
    expect(offenders).toEqual([]);
  });

  it("src/phone does not import Tauri, router, query library, or .design-ref", () => {
    const offenders: string[] = [];
    for (const file of walk(PHONE_DIR)) {
      if (!/\.[cm]?[jt]sx?$/.test(file) || /\.test\.[jt]sx?$/.test(file)) {
        continue;
      }
      const source = fs.readFileSync(file, "utf8");
      for (const spec of extractImportSpecifiers(source)) {
        if (
          spec.startsWith("@tauri-apps/") ||
          spec.startsWith("react-router") ||
          spec.startsWith("@tanstack/react-query") ||
          spec.includes(".design-ref")
        ) {
          offenders.push(`${path.relative(ROOT, file)} -> ${spec}`);
        }
      }
      expect(source, path.relative(ROOT, file)).not.toMatch(/\bstyle=\{\{/);
    }
    expect(offenders).toEqual([]);
  });

  it("phone.html has no inline script or style", () => {
    const html = fs.readFileSync(path.join(ROOT, "phone.html"), "utf8");
    expect(html).not.toMatch(/<style\b/i);
    expect(html).not.toMatch(/\sstyle=/i);
    for (const match of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)) {
      expect(match[1]).toMatch(/\bsrc=/i);
      expect(match[2].trim()).toBe("");
    }
  });
});
