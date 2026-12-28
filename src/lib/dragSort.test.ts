import { describe, expect, it } from "vitest";
import { moved } from "./dragSort";

describe("moved", () => {
  it("moves one item and leaves the original alone", () => {
    const list = ["a", "b", "c", "d"];
    expect(moved(list, 3, 0)).toEqual(["d", "a", "b", "c"]);
    expect(moved(list, 0, 2)).toEqual(["b", "c", "a", "d"]);
    expect(list).toEqual(["a", "b", "c", "d"]);
  });

  it("ignores moves that go nowhere", () => {
    const list = ["a", "b"];
    expect(moved(list, 1, 1)).toBe(list);
    expect(moved(list, 0, 2)).toBe(list);
    expect(moved(list, -1, 0)).toBe(list);
  });
});
