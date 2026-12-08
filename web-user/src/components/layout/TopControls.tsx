import { Combobox as Select } from 'glisse';
import { Moon, Sun } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { SUPPORTED_LOCALES } from '@/locales/ui';
import { useI18n } from '@/providers/i18n';
import { useTheme } from '@/providers/theme';
import { cn } from '@/lib/utils';

export function TopControls({ className }: { className?: string }) {
  const { locale, setLocale, locales, t } = useI18n();
  const { theme, toggleTheme } = useTheme();
  const themeLabel = theme === 'dark' ? t('theme.light') : t('theme.dark');

  return (
    <div className={cn('flex items-center gap-2', className)}>
      <Select
        aria-label="Language / 语言"
        size="md"
        items={SUPPORTED_LOCALES.map((code) => ({ value: code, label: locales[code] }))}
        value={locale}
        onValueChange={(next) => {
          const code = SUPPORTED_LOCALES.find((candidate) => candidate === next);
          if (code) setLocale(code);
        }}
      />
      <Button
        variant="outline"
        size="icon"
        onClick={toggleTheme}
        aria-label={themeLabel}
        title={themeLabel}
        icon={theme === 'dark' ? <Sun /> : <Moon />}
      />
    </div>
  );
}
