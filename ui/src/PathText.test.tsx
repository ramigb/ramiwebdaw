import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import PathText from "./PathText";

afterEach(cleanup);

describe("PathText", () => {
  it("unix path: textContent is the full path, tail is the last segment", () => {
    const { container } = render(() => (
      <PathText path="/home/me/beats/song1" />
    ));
    const el = container.querySelector(".path-text")!;
    expect(el.textContent).toBe("/home/me/beats/song1");
    expect(el.getAttribute("title")).toBe("/home/me/beats/song1");
    expect(el.querySelector(".path-head")!.textContent).toBe("/home/me/beats");
    expect(el.querySelector(".path-tail")!.textContent).toBe("/song1");
  });

  it("windows path: splits on the last backslash", () => {
    const { container } = render(() => (
      <PathText path={"C:\\Users\\me\\proj"} />
    ));
    const el = container.querySelector(".path-text")!;
    expect(el.textContent).toBe("C:\\Users\\me\\proj");
    expect(el.querySelector(".path-head")!.textContent).toBe("C:\\Users\\me");
    expect(el.querySelector(".path-tail")!.textContent).toBe("\\proj");
  });

  it("a name without a separator is all tail", () => {
    const { container } = render(() => <PathText path="untitled.wav" />);
    const el = container.querySelector(".path-text")!;
    expect(el.textContent).toBe("untitled.wav");
    expect(el.querySelector(".path-head")!.textContent).toBe("");
    expect(el.querySelector(".path-tail")!.textContent).toBe("untitled.wav");
  });
});
