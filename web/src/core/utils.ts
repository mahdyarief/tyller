import { type ClassValue, clsx } from "clsx";
import { twMerge } from "tailwind-merge";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export function isMarkdownPath(path: string): boolean {
  return /\.(md|markdown|mdx)$/i.test(path);
}

export function isMermaidPath(path: string): boolean {
  return /\.(mmd|mermaid)$/i.test(path);
}

export function hasSourcePreview(path: string): boolean {
  return isMarkdownPath(path) || isMermaidPath(path);
}

export function defaultSourceView(path: string): "rendered" | "raw" {
  return isMermaidPath(path) ? "rendered" : "raw";
}
