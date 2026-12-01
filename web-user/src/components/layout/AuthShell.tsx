import { Shield } from 'lucide-react';
import type { ReactNode } from 'react';
import { TopControls } from './TopControls';

interface AuthShellProps {
  appName?: string;
  appDescription?: string | null;
  logo?: string | null;
  children: ReactNode;
}

export function AuthShell({
  appName = 'Xboard',
  appDescription,
  logo,
  children,
}: AuthShellProps) {
  return (
    <div className="min-h-dvh flex flex-col bg-background text-foreground">
      <header className="mx-auto flex w-full max-w-5xl items-center justify-between px-5 py-5">
        <div className="flex items-center gap-2.5">
          {logo ? (
            <img src={logo} alt={appName} className="h-7 w-7 rounded-md object-contain" />
          ) : (
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand text-brand-fg">
              <Shield className="h-4 w-4" />
            </div>
          )}
          <span className="text-lg font-semibold tracking-tight">{appName}</span>
        </div>
        <TopControls />
      </header>

      <main className="flex flex-1 items-center justify-center px-4 py-8">
        <div className="w-full max-w-md rounded-xl border border-border bg-surface p-6 sm:p-8 shadow-xs">
          {children}
        </div>
      </main>

      {appDescription && (
        <footer className="py-5 text-center text-xs text-muted px-4">
          {appDescription}
        </footer>
      )}
    </div>
  );
}
