import { Glass } from 'glisse';
import { ChartNoAxesColumnIncreasing, Files, Layers3 } from 'lucide-react';
import type { ReactNode } from 'react';
import { useI18n } from '@/providers/i18n';
import { TopControls } from './TopControls';
import './LoginShell.css';

export function LoginShell({ children, logo, description }: {
  children: ReactNode;
  logo?: string | null;
  description?: string | null;
}) {
  const { t } = useI18n();
  const features = [
    { Icon: Layers3, label: t('login.subscriptions') },
    { Icon: ChartNoAxesColumnIncreasing, label: t('login.traffic') },
    { Icon: Files, label: t('login.billing') },
  ];

  return (
    <div className="login-stage">
      <div className="login-landscape" data-glisse-backdrop="" aria-hidden="true" />
      <div className="login-plane" aria-hidden="true" />
      <header className="login-header">
        <div className="login-brand">
          {logo ? <img src={logo} alt="" /> : <i aria-hidden="true" />} Xboard
        </div>
        <TopControls />
      </header>
      <main className="login-layout">
        <section className="login-story">
          <h2>{t('login.headline')} <em>{t('login.accent')}</em></h2>
          <p>{description || t('login.summary')}</p>
          <ul>{features.map(({ Icon, label }) => (
            <li key={label}><Icon aria-hidden="true" />{label}</li>
          ))}</ul>
        </section>
        <Glass variant="regular" className="login-card">{children}</Glass>
      </main>
      <footer className="login-footer">© {new Date().getFullYear()} Xboard</footer>
    </div>
  );
}
