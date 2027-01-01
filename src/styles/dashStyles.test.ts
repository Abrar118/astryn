import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, it } from "vitest";

// Styles removed by mistake do not fail any component test, so check the names.
it("has a style for every dash- class the pages use", () => {
  const css = readFileSync("src/styles/index.css", "utf8");
  const used = new Set<string>();
  for (const file of readdirSync("src", { recursive: true, encoding: "utf8" })) {
    if (!file.endsWith(".tsx") || file.endsWith(".test.tsx")) continue;
    const source = readFileSync(join("src", file), "utf8");
    for (const [name] of source.matchAll(/(?<=["'\s`])dash-[a-z]+(-[a-z]+)*(?=["'\s`])/g)) used.add(name);
  }
  const missing = [...used].filter((name) => !new RegExp(`\\.${name}(?![\\w-])`).test(css));
  expect(missing).toEqual([]);
});
