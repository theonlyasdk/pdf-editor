import { afterEach, expect, it, vi } from "vitest";
import { watchDevicePixelRatio } from "../../src/components/ui/devicePixelRatio";

afterEach(() => vi.unstubAllGlobals());

it("refreshes both subscribers on successive reported and unreported scale changes", () => {
  const queries: EventTarget[] = [];
  let poll!: () => void;
  const testWindow = Object.assign(new EventTarget(), {
    devicePixelRatio: 1,
    matchMedia: vi.fn(() => {
      const query = new EventTarget();
      queries.push(query);
      return query;
    }),
    setInterval: vi.fn((callback: () => void) => { poll = callback; }),
  });
  vi.stubGlobal("document", { visibilityState: "visible" });
  vi.stubGlobal("window", testWindow);

  const canvas = vi.fn();
  const thumbnails = vi.fn();
  watchDevicePixelRatio(canvas);
  watchDevicePixelRatio(thumbnails);
  expect(testWindow.matchMedia).toHaveBeenLastCalledWith("(resolution: 1dppx)");
  expect(testWindow.setInterval).toHaveBeenCalledOnce();

  testWindow.devicePixelRatio = 1.25;
  queries[0].dispatchEvent(new Event("change"));
  expect(testWindow.matchMedia).toHaveBeenLastCalledWith("(resolution: 1.25dppx)");

  testWindow.devicePixelRatio = 1.5;
  poll();
  expect(testWindow.matchMedia).toHaveBeenLastCalledWith("(resolution: 1.5dppx)");
  testWindow.dispatchEvent(new Event("resize"));

  testWindow.devicePixelRatio = 1;
  testWindow.dispatchEvent(new Event("resize"));
  expect(testWindow.matchMedia).toHaveBeenLastCalledWith("(resolution: 1dppx)");
  expect(canvas).toHaveBeenCalledTimes(3);
  expect(thumbnails).toHaveBeenCalledTimes(3);
});
