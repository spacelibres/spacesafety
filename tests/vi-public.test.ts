import assert from "node:assert/strict";
import { LOCALES, LOCALE_LABELS, normaliseLocale } from "../src/lib/i18n";
import { messagesFor } from "../src/lib/i18n/tables";
import { VI_PRESETS } from "../src/lib/vi/palette-derive";
import { presetPalette, themeSurfaces, mix } from "../src/lib/vi/palette";
import { tokenCss } from "../src/lib/vi/tokens";

assert.equal(LOCALES.length, 22);
assert.equal(normaliseLocale("zh-Hant-HK"), "zh-TW");
const en = messagesFor("en");
const placeholders = (s: string) => (s.match(/\{\w+\}/g) ?? []).sort();
for (const language of LOCALES) {
  assert.equal(normaliseLocale(language), language);
  assert.ok(LOCALE_LABELS[language]);
  const messages = messagesFor(language);
  for (const [key, reference] of Object.entries(en)) {
    if (!/^(sky|palette|theme)\./.test(key)) continue;
    assert.ok(messages[key]?.trim(), language + " " + key);
    assert.deepEqual(placeholders(messages[key]), placeholders(reference), language + " " + key);
  }
  if (language !== "en") {
    for (const key of ["sky.sky", "sky.explore", "sky.timeline", "sky.signalNote", "sky.caution", "palette.global"]) {
      assert.notEqual(messages[key], en[key], language + " " + key);
    }
  }
}
for (const preset of VI_PRESETS) {
  const p = presetPalette(preset.id);
  const css = tokenCss(p);
  assert.ok(css.includes(`--theme-primary: ${preset.primary};`));
  assert.ok(css.includes(`--blue: ${p.primaryOnLight};`));
  assert.ok(css.includes(`--blue: ${p.primaryOnDark};`));
  const dark = themeSurfaces(p, "dark");
  assert.equal(dark.card, mix(p.deep, p.surface, 0.08));
  assert.equal(dark.border, mix(p.deep, p.surface, 0.22));
  assert.equal(dark.textDim, mix(p.deep, p.surface, 0.72));
}
console.log("Public VI controls and translations passed.");
