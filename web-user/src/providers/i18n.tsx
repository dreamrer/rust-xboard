import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from 'react';
import enUSBackend from '@/locales/backend/en-US.json';
import ruRUBackend from '@/locales/backend/ru-RU.json';
import zhCNBackend from '@/locales/backend/zh-CN.json';
import zhTWBackend from '@/locales/backend/zh-TW.json';
import { LOCALE_LABELS, type SupportedLocale, UI_MESSAGES } from '@/locales/ui';

const LOCALE_STORAGE_KEY = 'xboard_locale';

const BACKEND_DICTIONARIES: Record<SupportedLocale, Record<string, string>> = {
  'zh-CN': zhCNBackend,
  'zh-TW': zhTWBackend,
  'en-US': enUSBackend,
  'ru-RU': ruRUBackend,
};

function detectInitialLocale(): SupportedLocale {
  try {
    const saved = window.localStorage.getItem(LOCALE_STORAGE_KEY);
    if (saved === 'zh-CN' || saved === 'zh-TW' || saved === 'en-US' || saved === 'ru-RU') {
      return saved;
    }
  } catch {
    // ignore storage errors
  }
  const nav = navigator.language.toLowerCase();
  if (nav.startsWith('zh-tw') || nav.startsWith('zh-hk')) return 'zh-TW';
  if (nav.startsWith('ru')) return 'ru-RU';
  if (nav.startsWith('en')) return 'en-US';
  return 'zh-CN';
}

export interface I18nContextValue {
  locale: SupportedLocale;
  setLocale: (next: SupportedLocale) => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  locales: typeof LOCALE_LABELS;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export function I18nProvider({ children }: { children: ReactNode }) {
  const [locale, setLocaleState] = useState<SupportedLocale>(detectInitialLocale);

  const setLocale = useCallback((next: SupportedLocale) => {
    setLocaleState(next);
    try {
      window.localStorage.setItem(LOCALE_STORAGE_KEY, next);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    document.documentElement.lang = locale;
  }, [locale]);

  const t = useCallback(
    (key: string, params?: Record<string, string | number>): string => {
      const uiTable = UI_MESSAGES[locale];
      const backendTable = BACKEND_DICTIONARIES[locale];
      let template =
        uiTable[key] ??
        backendTable[key] ??
        UI_MESSAGES['en-US'][key] ??
        key;

      if (params) {
        for (const [paramKey, paramVal] of Object.entries(params)) {
          template = template.replaceAll(`:${paramKey}`, String(paramVal));
        }
      }
      return template;
    },
    [locale],
  );

  const value = useMemo<I18nContextValue>(
    () => ({
      locale,
      setLocale,
      t,
      locales: LOCALE_LABELS,
    }),
    [locale, setLocale, t],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  const ctx = useContext(I18nContext);
  if (!ctx) {
    throw new Error('useI18n must be used within I18nProvider');
  }
  return ctx;
}
