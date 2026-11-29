// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { MAX_PNG_SIDE, pngScale, standaloneSvg, textToBase64 } from "./diagramImage";

describe("diagramImage", () => {
  it("builds a standalone svg with the view box of the diagram and a background", () => {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    const world = document.createElementNS(ns, "g") as SVGGElement;
    world.setAttribute("transform", "translate(5 5) scale(0.3)");
    const rect = document.createElementNS(ns, "rect");
    rect.setAttribute("class", "er-card");
    const hidden = document.createElementNS(ns, "g");
    hidden.setAttribute("data-no-export", "");
    world.append(rect, hidden);
    svg.append(world);
    document.body.append(svg);
    const out = standaloneSvg(world, { x: 10, y: 20, w: 300, h: 100 }, "#101010");
    expect(out.width).toBe(364);
    expect(out.height).toBe(164);
    expect(out.svg.startsWith('<?xml version="1.0" encoding="UTF-8"?>')).toBe(true);
    expect(out.svg).toContain('viewBox="-22 -12 364 164"');
    expect(out.svg).toContain('fill="#101010"');
    expect(out.svg).not.toContain("transform=");
    expect(out.svg).not.toContain("data-no-export");
    svg.remove();
  });

  it("scales png output and encodes utf-8 text", () => {
    expect(pngScale(1000, 500)).toBe(2);
    expect(pngScale(MAX_PNG_SIDE * 2, 10)).toBe(0.5);
    expect(atob(textToBase64("a"))).toBe("a");
    expect(textToBase64("ñ")).toBe(btoa("Ã±"));
  });
});
