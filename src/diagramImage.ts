// Exportar el diagrama como imagen. El dibujo de pantalla depende de hojas de estilo, así que se clona el SVG con los
// estilos ya calculados en cada elemento: el archivo resultante se ve igual en cualquier visor, sin el CSS de la app.

const PROPS = [
  "fill",
  "fill-opacity",
  "stroke",
  "stroke-width",
  "stroke-opacity",
  "stroke-dasharray",
  "stroke-linecap",
  "stroke-linejoin",
  "opacity",
  "font-family",
  "font-size",
  "font-weight",
  "letter-spacing",
  "text-anchor",
  "dominant-baseline",
  "paint-order",
  "visibility",
  "display",
];

const NS = "http://www.w3.org/2000/svg";
const PADDING = 32;
/** Lado máximo del PNG en píxeles: más allá los navegadores fallan al dibujar el lienzo. */
export const MAX_PNG_SIDE = 8192;

function inlineStyles(source: Element, copy: Element) {
  const computed = getComputedStyle(source);
  const style = PROPS.map((p) => {
    const v = computed.getPropertyValue(p);
    return v ? `${p}:${v}` : "";
  })
    .filter(Boolean)
    .join(";");
  if (style) copy.setAttribute("style", style);
  const a = source.children;
  const b = copy.children;
  for (let i = 0; i < a.length && i < b.length; i++) inlineStyles(a[i], b[i]);
}

export interface ImageSvg {
  svg: string;
  width: number;
  height: number;
}

/**
 * SVG autónomo del grupo `world` (el diagrama sin zoom ni desplazamiento). `box` es el rectángulo que ocupa en
 * coordenadas del diagrama; `background` el color de fondo.
 */
export function standaloneSvg(world: SVGGElement, box: { x: number; y: number; w: number; h: number }, background: string): ImageSvg {
  const clone = world.cloneNode(true) as SVGGElement;
  inlineStyles(world, clone);
  clone.removeAttribute("transform");
  clone.removeAttribute("style");
  // los elementos que solo sirven para la interacción no van al archivo
  clone.querySelectorAll("[data-no-export]").forEach((n) => n.remove());
  const width = Math.ceil(box.w + PADDING * 2);
  const height = Math.ceil(box.h + PADDING * 2);
  const root = document.createElementNS(NS, "svg");
  root.setAttribute("xmlns", NS);
  root.setAttribute("width", String(width));
  root.setAttribute("height", String(height));
  root.setAttribute("viewBox", `${box.x - PADDING} ${box.y - PADDING} ${width} ${height}`);
  const bg = document.createElementNS(NS, "rect");
  bg.setAttribute("x", String(box.x - PADDING));
  bg.setAttribute("y", String(box.y - PADDING));
  bg.setAttribute("width", String(width));
  bg.setAttribute("height", String(height));
  bg.setAttribute("fill", background);
  root.append(bg, clone);
  return { svg: `<?xml version="1.0" encoding="UTF-8"?>\n${new XMLSerializer().serializeToString(root)}`, width, height };
}

/** Texto a base64 (UTF-8). */
export function textToBase64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

/** Escala del PNG: el doble para que se vea nítido, sin pasar del lado máximo. */
export function pngScale(width: number, height: number): number {
  return Math.min(2, MAX_PNG_SIDE / Math.max(width, height, 1));
}

/** Dibuja el SVG en un lienzo y devuelve el PNG en base64. */
export async function svgToPngBase64(image: ImageSvg): Promise<string> {
  const scale = pngScale(image.width, image.height);
  const url = URL.createObjectURL(new Blob([image.svg], { type: "image/svg+xml;charset=utf-8" }));
  try {
    const img = new Image();
    img.decoding = "async";
    await new Promise<void>((resolve, reject) => {
      img.onload = () => resolve();
      img.onerror = () => reject(new Error("No se pudo dibujar la imagen."));
      img.src = url;
    });
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(image.width * scale));
    canvas.height = Math.max(1, Math.round(image.height * scale));
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("No se pudo dibujar la imagen.");
    ctx.scale(scale, scale);
    ctx.drawImage(img, 0, 0, image.width, image.height);
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
    if (!blob) throw new Error("No se pudo dibujar la imagen.");
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let binary = "";
    for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    return btoa(binary);
  } finally {
    URL.revokeObjectURL(url);
  }
}
