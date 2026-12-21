/**
 * The CSS token block for a palette.
 *
 * Shared by `tools/vi.ts` (which writes `src/app/vi-tokens.css` at build time)
 * and the layout (which injects the same block at request time when the reader
 * has chosen a palette other than the default). One implementation, so the
 * stylesheet and the injected override can never disagree — the whole reason the
 * "generate, then hand-edit" pattern was banned in `CONTRIBUTING.md` §9.
 */

import { contrastRatio, mix, themeSurfaces, withAlpha, type ViPalette } from "./palette";

export function tokenCss(palette: ViPalette): string {
  const dark = themeSurfaces(palette, "dark");
  const light = themeSurfaces(palette, "light");

  // The declarations only: the braces are written by the caller. An earlier
  // version emitted `${selector} {` and stripped it again with a regex, which
  // quietly stopped matching when the first line changed — leaving a stray `{`
  // after `[data-theme="light"] {` and breaking the whole stylesheet.
  const foreground = (background: string) =>
    contrastRatio(background, "#FFFFFF") >= contrastRatio(background, "#000000") ? "#FFFFFF" : "#000000";
  const block = (surfaces: typeof dark) => {
    // vi.spacelibre.cn 1.5.34 applyGlobalTheme. Keep the exact brand shade
    // separate from the contrast-adjusted primary used for small data labels.
    const shade = surfaces.mode === "dark" ? palette.primaryOnDark : palette.primaryOnLight;
    return [
      ...Object.entries(surfaces).map(([key, value]) =>
        key === "mode" ? null : `  --${kebab(key)}: ${value};`,
      ).filter((line): line is string => line !== null),
      `  --blue: ${shade};`,
      `  --cloud: var(--bg);`,
      `  --navy: var(--text);`,
      `  --muted: var(--text-dim);`,
      `  --line: var(--border);`,
      `  --dark: ${palette.deep};`,
      `  --panel: ${surfaces.mode === "dark" ? surfaces.bgElev : palette.deep};`,
      `  --panel-ink: ${palette.surface};`,
      `  --panel-muted: ${mix(palette.deep, palette.surface, 0.72)};`,
      `  --chip: var(--navy);`,
      `  --chip-ink: var(--cloud);`,
      `  --theme-primary: ${palette.primary};`,
      `  --theme-secondary: var(--color-secondary);`,
      `  --theme-accent: var(--color-accent);`,
      `  --theme-on-primary: ${foreground(shade)};`,
      `  --color-primary: ${shade};`,
      `  --color-secondary: ${palette.secondary};`,
      `  --color-accent: ${palette.accent};`,
      `  --color-success: ${palette.success};`,
      `  --color-warning: ${palette.warning};`,
      `  --color-danger: ${palette.danger};`,
      // Risk bands map onto semantic roles, never onto decorative accents: a
      // high-risk conjunction must stay red if the palette is ever re-themed.
      `  --risk-high: ${palette.danger};`,
      `  --risk-medium: ${palette.warning};`,
      `  --risk-low: ${palette.success};`,
      `  --risk-unknown: ${surfaces.textFaint};`,
      `  --color-planet: ${surfaces.mode === "dark" ? palette.planetOnDark : palette.planetOnLight};`,
      `  --glow-primary: ${withAlpha(surfaces.primary, 0.28)};`,
      `  --tint-primary: ${withAlpha(surfaces.primary, 0.08)};`,
      `  --tint-success: ${withAlpha(palette.success, 0.12)};`,
      `  --tint-danger: ${withAlpha(palette.danger, 0.12)};`,
      `  --tint-warning: ${withAlpha(palette.warning, 0.12)};`,
      // Derived surfaces the shell and the 3D canvas share, so a theme change
      // reaches the orbital view instead of leaving it on a fixed backdrop.
      // These were emitted by an earlier revision of this file and were lost when
      // it was rewritten; the stylesheet still references all three.
      `  --viewer-center: ${mix(surfaces.bg, palette.primary, surfaces.mode === "dark" ? 0.07 : 0.05)};`,
      `  --overlay: ${surfaces.mode === "dark" ? withAlpha(palette.deep, 0.72) : withAlpha("#FFFFFF", 0.82)};`,
      `  --on-primary: ${foreground(surfaces.primary)};`,
      // -------------------------------------------------------------- aliases
      //
      // `globals.css` was written against a naming scheme this generator never
      // emitted, so eight `var()` references resolved to nothing. CSS does not
      // warn on an undefined custom property — the whole declaration is dropped —
      // so the sidebar had no width, the hover and diff-stripe backgrounds were
      // transparent, and the status colours were inherited from a parent.
      //
      // The aliases live here rather than as a rename in `globals.css` so the
      // token file stays the only place that names colours: a future palette
      // change reaches every alias at once.
      `  --bg-elev-1: ${surfaces.bgElev};`,
      `  --bg-elev-2: ${surfaces.bgElev2};`,
      `  --bg-label: ${surfaces.bgElev2};`,
      `  --ok: ${palette.success};`,
      `  --bad: ${palette.danger};`,
      // The two ephemeris-source colours. An operator-supplied ephemeris is drawn
      // in the primary, a SpaceX optical pass in the accent, so the two can be told
      // apart on the same canvas.
      `  --operator-ephemeris: ${surfaces.primary};`,
      `  --spacex-optical: ${palette.accent};`,
      // A layout constant rather than a colour, sized by the VI rather than by
      // taste: the navigation uses the *horizontal* master (810 x 180), the VI
      // gives it a recommended minimum display width of 240 px, and the mark
      // needs clear space of 25% of its canvas height on every side. At 240 px
      // wide the mark is 53.3 px tall, so the clear space is 13.3 px and the rail
      // must be at least 240 + 2 x 13.3 = 266.7 px. 272 px leaves the rounding.
      `  --sidebar-w: 272px;`,
    ].join("\n");

  };

  const css = [
    `/* Generated by tools/vi.ts from ${palette.name} — do not edit by hand. */`,
    ``,
    `/* Dark is the product default: the orbital view reads best on a dark canvas. */`,
    `:root,\n[data-theme="dark"] {`,
    block(dark),
    `}`,
    ``,
    `[data-theme="light"] {`,
    block(light),
    `}`,
    ``,
  ].join("\n");

  return css;
}

function kebab(key: string): string {
  return key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
}
