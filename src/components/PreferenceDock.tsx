"use client";

import { useEffect, useId, useRef, useState } from "react";
import { LOCALES, LOCALE_LABELS } from "@/lib/i18n";
import { useLocale, useTranslator } from "@/lib/i18n/client";
import { LOGO_MARKS } from "@/lib/vi/logo-marks";
import { usePathname } from "next/navigation";
import { VI_PRESETS } from "@/lib/vi/palette-derive";
import type { ThemePreference } from "@/lib/vi/theme";

export type Preferences = { appearance: ThemePreference; scheme: string; primary: string; harmony: string };

function change(key: "theme" | "locale" | "palette", value: string) {
  document.cookie = `${key}=${value}; path=/; max-age=31536000; samesite=lax`;
  window.location.reload();
}

// VI 1.5.34 custom select. The active option takes focus for keyboard navigation.
function Picker({ label, value, options, select }: {
  label: string; value: string; options: { value: string; text: string }[]; select: (value: string) => void;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const current = options.findIndex(option => option.value === value);
  useEffect(() => {
    if (!open) return;
    list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus({ preventScroll: true });
    list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
    const outside = (e: PointerEvent) => {
      if (!trigger.current?.parentElement?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, [open]);

  return <div className="cs" onBlur={e => {
    if (!e.currentTarget.contains(e.relatedTarget)) setOpen(false);
  }} onKeyDown={e => {
    if (e.key === "Escape") {
      setOpen(false);
      trigger.current?.focus();
    }
    if (!["ArrowDown","ArrowUp","Home","End"].includes(e.key)) return;
    e.preventDefault();
    if (!open) return setOpen(true);
    const items = Array.from(list.current!.querySelectorAll("button"));
    const i = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : i + (e.key === "ArrowDown" ? 1 : -1);
    items[(next + items.length) % items.length].focus();
  }}>
    <button type="button" ref={trigger} className="cs-trigger" aria-label={label + " · " + options[current]?.text}
      aria-controls={id} aria-haspopup="listbox" aria-expanded={open} onClick={() => setOpen(!open)}>
      <span className="cs-value">{options[current]?.text}</span><span className="cs-caret" />
    </button>
    <div className="cs-list" hidden={!open} role="listbox" aria-label={label} id={id} ref={list}>
      {options.map(option => <button key={option.value} type="button" role="option" tabIndex={-1}
        className="cs-option" aria-selected={option.value === value} onClick={() => {
          setOpen(false);
          trigger.current?.focus();
          if (option.value !== value) select(option.value);
        }}>{option.text}</button>)}
    </div>
  </div>;
}

export function LanguagePicker() {
  const t = useTranslator();
  return <div className="lang-picker">
    <Picker label={t.t("nav.language")} value={useLocale()} select={code => change("locale", code)}
      options={LOCALES.map(value => ({ value, text: LOCALE_LABELS[value] }))} />
  </div>;
}

export function PreferenceDock({ appearance, scheme, primary, harmony }: Preferences) {
  const t = useTranslator();
  const [hex, setHex] = useState(primary);
  const pathname = usePathname();
  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: light)");
    const apply = () => {
      const root = document.documentElement;
      root.dataset.theme = appearance === "system" ? (media.matches ? "light" : "dark") : appearance;
      // A favicon lives outside the document and cannot inherit the SVG's CSS variables.
      const styles = getComputedStyle(root);
      const svg = LOGO_MARKS.icon.replace(/<title>[^<]*<\/title>/, "")
        .replaceAll("var(--color-primary)", styles.getPropertyValue("--color-primary").trim())
        .replaceAll("var(--color-planet)", styles.getPropertyValue("--color-planet").trim());
      document.querySelectorAll<HTMLLinkElement>('link[rel="icon"]').forEach(link => {
        link.type = "image/svg+xml";
        link.href = "data:image/svg+xml," + encodeURIComponent(svg);
      });
    };
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [appearance, scheme, primary, harmony, pathname]);

  return <div className="global-themebar">
    <div><span className="theme-status-dot" /><strong>{t.t("palette.global")}</strong>
      <span className="themebar-note">{t.t("palette.note")}</span>
    </div>
    <div className="themebar-controls">
      <Picker label={t.t("theme.label")} value={appearance} select={value => change("theme", value)}
        options={["system","light","dark"].map(value => ({ value, text: t.t(`theme.${value}`) }))} />
      <Picker label={t.t("palette.label")} value={scheme}
        select={value => change("palette", value === "custom" ? `custom:${primary}:auto` : value)}
        options={[...VI_PRESETS.map(p => p.id), "custom"].map(value => ({ value, text: t.t(`palette.${value}`) }))} />
      {scheme === "custom" && <div className="custom-controls">
        <input type="color" aria-label={t.t("palette.primary")} value={hex} onChange={e => setHex(e.target.value)} />
        <Picker label={t.t("palette.harmony")} value={harmony}
          select={mode => change("palette", `custom:${hex}:${mode}`)}
          options={["auto","split","triad","analogous"].map(value => ({ value, text: t.t(`palette.${value}`) }))} />
        <button className="cs-trigger" type="button" onClick={() => change("palette", `custom:${hex}:${harmony}`)}>{t.t("palette.apply")}</button>
      </div>}
    </div>
  </div>;
}
