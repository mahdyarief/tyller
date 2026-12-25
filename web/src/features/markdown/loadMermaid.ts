type MermaidTheme = "dark" | "default";

let seq = 0;

// Embed resolved colours so a copied SVG looks the same outside Tyller.
export function mermaidConfig(theme: MermaidTheme = mermaidTheme()) {
  const dark = theme === "dark";
  const css = getComputedStyle(document.documentElement);
  function color(token: string, light: string, night: string) {
    const value = css.getPropertyValue(token).trim();
    return /^#[a-f0-9]{6}$/i.test(value) ? value : dark ? night : light;
  }
  const background = color("--background", "#ffffff", "#1e1e1e");
  const panel = color("--sidebar", "#f5f6f7", "#272727");
  const text = color("--foreground", "#111111", "#e2e2e2");
  const line = color("--muted-foreground", "#656565", "#ababab");
  const accent = color("--sidebar-ring", "#147442", "#8bdba1");
  // Chart series use the theme's terminal hues.
  const blue = color("--terminal-ansi-blue", "#2f6bb5", "#6ea8e8");
  const hues = [
    color("--terminal-ansi-green", "#2f7d4f", "#6ec48f"),
    color("--terminal-ansi-magenta", "#8a4fb5", "#b98ce0"),
    color("--terminal-ansi-cyan", "#227d85", "#5fc6cc"),
    color("--terminal-ansi-red", "#c0392f", "#e35d5d"),
  ];
  // Second, so a line stands out on the bars; too light for labels on a slice.
  const yellow = color("--terminal-ansi-yellow", "#a37413", "#e0b34d");
  return {
    startOnLoad: false,
    securityLevel: "strict" as const,
    suppressErrorRendering: true,
    theme,
    look: "classic" as const,
    themeVariables: {
      background,
      primaryColor: panel,
      primaryTextColor: text,
      primaryBorderColor: accent,
      lineColor: line,
      textColor: text,
      mainBkg: panel,
      nodeBorder: accent,
      nodeTextColor: text,
      edgeLabelBackground: background,
      clusterBkg: background,
      clusterBorder: line,
      actorBkg: panel,
      actorBorder: accent,
      actorTextColor: text,
      ...Object.fromEntries(
        [blue, ...hues, line].map((hue, i) => [`pie${i + 1}`, hue]),
      ),
      pieOpacity: "1",
      pieStrokeColor: background,
      pieOuterStrokeColor: background,
      pieSectionTextColor: background,
      pieTitleTextColor: text,
      pieLegendTextColor: text,
      xyChart: {
        backgroundColor: background,
        titleColor: text,
        xAxisLabelColor: text,
        xAxisTitleColor: text,
        xAxisTickColor: line,
        xAxisLineColor: line,
        yAxisLabelColor: text,
        yAxisTitleColor: text,
        yAxisTickColor: line,
        yAxisLineColor: line,
        plotColorPalette: [blue, yellow, ...hues].join(","),
      },
    },
    themeCSS: `
      .node, .node *, .cluster rect, .actor, .edgeLabel, [filter*="drop-shadow"] {
        filter: none !important; box-shadow: none !important; text-shadow: none !important;
      }
      .node .label-container, .node .basic, .actor { stroke-width: 1.5px; }
      .flowchart-link { stroke-width: 1.5px; }
    `,
  };
}

export function watchMermaidTheme(update: (theme: MermaidTheme) => void) {
  let current = mermaidTheme();
  const observer = new MutationObserver(() => {
    const next = mermaidTheme();
    if (next === current) return;
    current = next;
    update(next);
  });
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["class"],
  });
  return () => observer.disconnect();
}

/** Renders Mermaid source to an SVG string, in strict mode (sanitized labels, no click handlers). */
export async function renderMermaid(
  code: string,
  theme: MermaidTheme,
  options: Record<string, unknown> = {},
): Promise<string> {
  const { default: mermaid } = await import("mermaid");
  mermaid.initialize({ ...mermaidConfig(theme), ...options });
  const id = `tyller-mermaid-${++seq}`;
  try {
    return (await mermaid.render(id, code)).svg;
  } catch (error) {
    // A failed render can leave its scratch element behind.
    document.getElementById(id)?.remove();
    document.getElementById(`d${id}`)?.remove();
    throw error;
  }
}

export function mermaidTheme(): MermaidTheme {
  return document.documentElement.classList.contains("dark")
    ? "dark"
    : "default";
}
