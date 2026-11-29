// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import {
  loadSnippets,
  MAX_SNIPPETS,
  removeSnippet,
  saveSnippets,
  snippetProblem,
  upsertSnippet,
  userCompletions,
  type UserSnippet,
} from "./userSnippets";

const s = (abbr: string, template = "select 1"): UserSnippet => ({ abbr, description: "", template });

describe("userSnippets", () => {
  beforeEach(() => localStorage.clear());

  it("checks the abbreviation and the template", () => {
    expect(snippetProblem(s("mi_sel"))).toBeNull();
    for (const bad of ["", "1a", "con espacio", "a-b", "x".repeat(25)]) expect(snippetProblem(s(bad))).toBe("abbr");
    expect(snippetProblem(s("ok", "   "))).toBe("template");
    expect(snippetProblem(s("ok", "x".repeat(20001)))).toBe("template");
  });

  it("round-trips and ignores corrupt or invalid entries", () => {
    expect(loadSnippets()).toEqual([]);
    saveSnippets([{ abbr: "a1", description: "uno", template: "select ${x}" }]);
    expect(loadSnippets()).toEqual([{ abbr: "a1", description: "uno", template: "select ${x}" }]);
    localStorage.setItem("hyrax-snippets", JSON.stringify([{ abbr: "bad name", template: "x" }, { abbr: "ok", template: "y" }, 5]));
    expect(loadSnippets()).toEqual([{ abbr: "ok", description: "", template: "y" }]);
    localStorage.setItem("hyrax-snippets", "{no");
    expect(loadSnippets()).toEqual([]);
  });

  it("adds, replaces by abbreviation ignoring case, renames and removes", () => {
    let list = upsertSnippet([], s("b"));
    list = upsertSnippet(list, s("A"));
    expect(list.map((x) => x.abbr)).toEqual(["A", "b"]);
    list = upsertSnippet(list, { abbr: "a", description: "nuevo", template: "z" });
    expect(list).toHaveLength(2);
    expect(list[0].description).toBe("nuevo");
    list = upsertSnippet(list, s("c"), "b");
    expect(list.map((x) => x.abbr)).toEqual(["a", "c"]);
    expect(removeSnippet(list, "a").map((x) => x.abbr)).toEqual(["c"]);
  });

  it("never keeps more than the maximum and turns them into completions", () => {
    let list: UserSnippet[] = [];
    for (let i = 0; i < MAX_SNIPPETS + 5; i++) list = upsertSnippet(list, s("s" + i));
    expect(list).toHaveLength(MAX_SNIPPETS);
    saveSnippets([s("hola", "select ${a}")]);
    const [c] = userCompletions();
    expect(c.label).toBe("hola");
  });
});
