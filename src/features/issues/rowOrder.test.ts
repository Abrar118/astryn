import { describe, expect, it } from "vitest";
import type { Task } from "@/lib/tracker";
import { dropPosition, nestTasks, positionBetween } from "./rowOrder";

const t = (id: string, over: Record<string, unknown> = {}) => ({ id, parentId: null, ...over }) as unknown as Task;

describe("dropPosition", () => {
  const peers = [t("a", { position: 1 }), t("b", { position: 2 }), t("c", { position: 4 })];

  it("places before the target, between its neighbours", () => {
    expect(dropPosition(peers, "b")).toBe(1.5);
    expect(dropPosition(peers, "a")).toBe(0);
  });

  it("places last when there is no target", () => {
    expect(dropPosition(peers, null)).toBe(5);
    expect(dropPosition([], null)).toBe(1);
  });
});

describe("positionBetween", () => {
  it("steps off the one neighbour it has", () => {
    expect(positionBetween(null, 3)).toBe(2);
    expect(positionBetween(3, null)).toBe(4);
  });
});

describe("nestTasks", () => {
  it("nests a sub-task under a parent in the same group", () => {
    const { roots, kids } = nestTasks([t("p"), t("c", { parentId: "p" })], () => true);
    expect(roots.map((x) => x.id)).toEqual(["p"]);
    expect(kids.get("p")?.map((x) => x.id)).toEqual(["c"]);
  });

  it("keeps a sub-task whose parent is elsewhere, or that can't nest, as its own row", () => {
    expect(nestTasks([t("c", { parentId: "gone" })], () => true).roots.map((x) => x.id)).toEqual(["c"]);
    expect(nestTasks([t("p"), t("c", { parentId: "p" })], () => false).roots.map((x) => x.id)).toEqual(["p", "c"]);
  });
});
