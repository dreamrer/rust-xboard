import type { ReactNode } from 'react';
import { useI18n } from '@/providers/i18n';
import { TopControls } from './TopControls';

interface AuthShellProps {
  appName?: string;
  appDescription?: string | null;
  logo?: string | null;
  children: ReactNode;
}

function BrandMark({ logo, appName }: { logo?: string | null; appName: string }) {
  if (logo) {
    return <img src={logo} alt={appName} className="h-8 w-8 rounded-xl object-contain" />;
  }
  return (
    <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-sky-500/20 ring-1 ring-sky-300/30 text-sky-300">
      <svg viewBox="0 0 24 24" fill="none" className="h-5 w-5" aria-hidden="true">
        <path
          d="M4 12C4 7.58172 7.58172 4 12 4C16.4183 4 20 7.58172 20 12C20 16.4183 16.4183 20 12 20"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
        />
        <path
          d="M7.5 16.5L16.5 7.5M16.5 7.5H11M16.5 7.5V13"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    </div>
  );
}

export function AuthShell({
  appName = 'Xboard',
  appDescription,
  logo,
  children,
}: AuthShellProps) {
  const { t } = useI18n();

  return (
    <div className="min-h-dvh grid grid-cols-1 lg:grid-cols-12 bg-background text-foreground">
      {/* Left Architectural Showcase Stage (Desktop) */}
      <aside className="relative hidden lg:flex lg:col-span-5 xl:col-span-6 flex-col justify-between overflow-hidden bg-[#060d1b] p-10 xl:p-14 text-slate-100">
        {/* Bespoke Geodesic Network Artwork */}
        <svg
          viewBox="0 0 800 900"
          fill="none"
          className="pointer-events-none absolute inset-0 h-full w-full object-cover opacity-90"
          aria-hidden="true"
        >
          <defs>
            <radialGradient id="xb-glow-primary" cx="25%" cy="20%" r="65%">
              <stop offset="0%" stopColor="#0284c7" stopOpacity="0.34" />
              <stop offset="55%" stopColor="#0c4a6e" stopOpacity="0.12" />
              <stop offset="100%" stopColor="#060d1b" stopOpacity="0" />
            </radialGradient>
            <radialGradient id="xb-glow-secondary" cx="85%" cy="78%" r="55%">
              <stop offset="0%" stopColor="#38bdf8" stopOpacity="0.22" />
              <stop offset="100%" stopColor="#060d1b" stopOpacity="0" />
            </radialGradient>
            <linearGradient id="xb-arc-stroke" x1="0" y1="0" x2="800" y2="900" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#38bdf8" stopOpacity="0.55" />
              <stop offset="50%" stopColor="#0284c7" stopOpacity="0.2" />
              <stop offset="100%" stopColor="#94a3b8" stopOpacity="0.06" />
            </linearGradient>
          </defs>

          <rect width="800" height="900" fill="url(#xb-glow-primary)" />
          <rect width="800" height="900" fill="url(#xb-glow-secondary)" />

          {/* Architectural Meridian Arcs */}
          <circle cx="680" cy="180" r="340" stroke="url(#xb-arc-stroke)" strokeWidth="1.2" />
          <circle cx="680" cy="180" r="490" stroke="url(#xb-arc-stroke)" strokeWidth="1" strokeDasharray="5 7" />
          <circle cx="680" cy="180" r="650" stroke="url(#xb-arc-stroke)" strokeWidth="1" />
          <path
            d="M-80 680 C 180 510, 440 530, 860 280"
            stroke="url(#xb-arc-stroke)"
            strokeWidth="1.5"
          />
          <path
            d="M-60 760 C 240 610, 510 620, 880 410"
            stroke="url(#xb-arc-stroke)"
            strokeWidth="1"
          />

          {/* Precision Node Intersections */}
          <circle cx="340" cy="196" r="4" fill="#38bdf8" />
          <circle cx="340" cy="196" r="12" stroke="#38bdf8" strokeOpacity="0.3" />
          <circle cx="496" cy="488" r="4.5" fill="#7dd3fc" />
          <circle cx="496" cy="488" r="14" stroke="#7dd3fc" strokeOpacity="0.25" />
          <circle cx="212" cy="574" r="3.5" fill="#38bdf8" fillOpacity="0.8" />
        </svg>

        <div className="relative z-10 flex items-center gap-3">
          <BrandMark logo={logo} appName={appName} />
          <span className="font-[var(--font-display)] text-xl font-bold tracking-tight text-white">
            {appName}
          </span>
        </div>

        <div className="relative z-10 max-w-lg space-y-4">
          <h2 className="font-[var(--font-display)] text-3xl xl:text-4xl font-semibold leading-[1.15] tracking-tight text-white">
            {appDescription || t('auth.signInSubtitle')}
          </h2>
          <p className="text-sm leading-relaxed text-slate-300/85">
            {t('plan.subtitle')}
          </p>
        </div>
      </aside>

      {/* Right Authentication Workspace */}
      <div className="flex min-h-dvh flex-col justify-between lg:col-span-7 xl:col-span-6 bg-background lg:bg-surface">
        <header className="flex w-full items-center justify-between px-5 py-5 sm:px-8">
          <div className="flex items-center gap-2.5 lg:invisible">
            {logo ? (
              <img src={logo} alt={appName} className="h-7 w-7 rounded-lg object-contain" />
            ) : (
              <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-brand text-brand-fg shadow-xs">
                <svg viewBox="0 0 24 24" fill="none" className="h-4 w-4" aria-hidden="true">
                  <path
                    d="M4 12C4 7.58172 7.58172 4 12 4C16.4183 4 20 7.58172 20 12C20 16.4183 16.4183 20 12 20"
                    stroke="currentColor"
                    strokeWidth="2.2"
                    strokeLinecap="round"
                  />
                  <path
                    d="M7.5 16.5L16.5 7.5M16.5 7.5H11M16.5 7.5V13"
                    stroke="currentColor"
                    strokeWidth="2.2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
              </div>
            )}
            <span className="font-[var(--font-display)] text-lg font-bold tracking-tight">
              {appName}
            </span>
          </div>
          <TopControls />
        </header>

        <main className="flex flex-1 items-center justify-center px-4 py-6 sm:px-8">
          <div className="w-full max-w-[420px] rounded-2xl border border-border bg-surface p-6 sm:p-8 shadow-[var(--shadow-card)] lg:border-0 lg:bg-transparent lg:p-2 lg:shadow-none">
            {children}
          </div>
        </main>

        <footer className="px-6 py-5 text-center text-xs text-muted lg:text-start lg:px-10">
          {appDescription ? (
            <span className="lg:hidden">{appDescription}</span>
          ) : (
            <span>© {new Date().getFullYear()} {appName}</span>
          )}
        </footer>
      </div>
    </div>
  );
}
