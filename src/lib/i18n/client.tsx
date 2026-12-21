"use client";

/**
 * Client-side i18n context.
 *
 * The provider receives the locale the *server* resolved for this request, so
 * the first client render matches the server HTML exactly. Switching language
 * writes the cookie and refreshes the route, letting the server re-render — that
 * keeps one source of truth for the chosen locale instead of two views of it
 * that can drift.
 */

import { createContext, useCallback, useContext, useMemo, type ReactNode } from "react";

import { DEFAULT_LOCALE, type Locale, type Messages, Translator } from "./index";
// From `tables`, never `registry`: the latter imports `next/headers`, which a
// client component cannot ship.
import { zhCN } from "./messages/zh-CN";
const LOCALE_COOKIE = "locale";

interface I18nContextValue {
  locale: Locale;
  t: Translator;
  setLocale: (locale: Locale) => void;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export function I18nProvider({
  locale,
  messages,
  children,
}: {
  locale: Locale;
  messages: Messages;
  children: ReactNode;
}) {
  const t = useMemo(() => new Translator({locale, messages}), [locale, messages]);

  const setLocale = useCallback((next: Locale) => {
    // One year, path-wide: the choice is a preference, not a session value.
    document.cookie = `${LOCALE_COOKIE}=${next}; path=/; max-age=31536000; samesite=lax`;
    // A full reload rather than `router.refresh()`: server components that read
    // the cookie during static generation would otherwise keep the old table.
    window.location.reload();
  }, []);

  const value = useMemo(() => ({ locale, t, setLocale }), [locale, t, setLocale]);
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

/**
 * Translator for the enclosing provider.
 *
 * Outside a provider it falls back to the default locale rather than throwing.
 * A component that renders standalone — the chart axis test server-renders one
 * on its own — would otherwise fail on a missing context that is not its
 * business. Every page in the app is inside the provider, so a reader never
 * sees the fallback language.
 */
export function useTranslator(fallback?: Translator): Translator {
  const ctx = useContext(I18nContext);
  if (ctx) return ctx.t;
  return fallback ?? new Translator({locale: DEFAULT_LOCALE, messages: zhCN});
}

export function useLocale(): Locale {
  const ctx = useContext(I18nContext);
  if (!ctx) throw new Error("useLocale must be used inside <I18nProvider>");
  return ctx.locale;
}
