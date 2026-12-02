import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from 'react';
import arSABackend from '@/locales/backend/ar-SA.json';
import enUSBackend from '@/locales/backend/en-US.json';
import esESBackend from '@/locales/backend/es-ES.json';
import frFRBackend from '@/locales/backend/fr-FR.json';
import jaJPBackend from '@/locales/backend/ja-JP.json';
import ruRUBackend from '@/locales/backend/ru-RU.json';
import zhCNBackend from '@/locales/backend/zh-CN.json';
import zhTWBackend from '@/locales/backend/zh-TW.json';
import {
  isRtlLocale,
  LOCALE_LABELS,
  SUPPORTED_LOCALES,
  type SupportedLocale,
  UI_MESSAGES,
} from '@/locales/ui';

const LOCALE_STORAGE_KEY = 'xboard_locale';

const BACKEND_DICTIONARIES: Record<SupportedLocale, Record<string, string>> = {
  'zh-CN': zhCNBackend,
  'zh-TW': zhTWBackend,
  'en-US': enUSBackend,
  'fr-FR': frFRBackend,
  'ja-JP': jaJPBackend,
  'ru-RU': ruRUBackend,
  'es-ES': esESBackend,
  'ar-SA': arSABackend,
};

function isSupportedLocale(val: string | null): val is SupportedLocale {
  return val !== null && (SUPPORTED_LOCALES as readonly string[]).includes(val);
}

function detectInitialLocale(): SupportedLocale {
  try {
    const saved = window.localStorage.getItem(LOCALE_STORAGE_KEY);
    if (isSupportedLocale(saved)) {
      return saved;
    }
  } catch {
    // ignore storage errors
  }
  const nav = navigator.language.toLowerCase();
  if (nav.startsWith('zh-tw') || nav.startsWith('zh-hk') || nav.startsWith('zh-mo')) {
    return 'zh-TW';
  }
  if (nav.startsWith('zh')) return 'zh-CN';
  if (nav.startsWith('fr')) return 'fr-FR';
  if (nav.startsWith('ja')) return 'ja-JP';
  if (nav.startsWith('ru')) return 'ru-RU';
  if (nav.startsWith('es')) return 'es-ES';
  if (nav.startsWith('ar')) return 'ar-SA';
  if (nav.startsWith('en')) return 'en-US';
  return 'zh-CN';
}

export interface I18nContextValue {
  locale: SupportedLocale;
  dir: 'ltr' | 'rtl';
  setLocale: (next: SupportedLocale) => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  locales: typeof LOCALE_LABELS;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export function I18nProvider({ children }: { children: ReactNode }) {
  const [locale, setLocaleState] = useState<SupportedLocale>(detectInitialLocale);
  const dir: 'ltr' | 'rtl' = isRtlLocale(locale) ? 'rtl' : 'ltr';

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
    document.documentElement.dir = dir;
  }, [dir, locale]);

  const t = useCallback(
    (key: string, params?: Record<string, string | number>): string => {
      const uiTable = UI_MESSAGES[locale];
      const backendTable = BACKEND_DICTIONARIES[locale];
      let template =
        uiTable[key] ??
        backendTable[key] ??
        UI_MESSAGES['en-US'][key] ??
        enUSBackend[key as keyof typeof enUSBackend] ??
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
      dir,
      setLocale,
      t,
      locales: LOCALE_LABELS,
    }),
    [dir, locale, setLocale, t],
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
