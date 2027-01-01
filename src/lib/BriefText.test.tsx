// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { BriefText } from "./BriefText";

describe("BriefText", () => {
  afterEach(cleanup);

  it("formats bold text and never makes links, images or HTML elements", () => {
    const { container } = render(
      <BriefText content={"**Urgent** [open](https://example.com) ![pic](https://example.com/a.png) <img src=x>"} />,
    );
    expect(screen.getByText("Urgent").tagName).toBe("STRONG");
    expect(screen.getByText("open").tagName).toBe("SPAN");
    expect(container.querySelector("a, img")).toBeNull();
    expect(container.textContent).not.toContain("**");
  });
});
