import { useQuery } from '@tanstack/react-query';
import { Link, Outlet, useNavigate, useRouterState } from '@tanstack/react-router';
import {
  BookOpen,
  CreditCard,
  Gift,
  LayoutDashboard,
  LogOut,
  Menu,
  MessageSquare,
  Receipt,
  Server,
  Shield,
  UserCog,
  Users,
  Wallet,
  X,
} from 'lucide-react';
import { useState } from 'react';
import { apiClient, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { formatCents } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useAuth } from '@/providers/auth';
import { useI18n } from '@/providers/i18n';
import { TopControls } from './TopControls';

export function AppShell() {
  const { t } = useI18n();
  const { logout } = useAuth();
  const navigate = useNavigate();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const [mobileOpen, setMobileOpen] = useState(false);

  const userQuery = useQuery({
    queryKey: ['user', 'info'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/info')),
    staleTime: 30_000,
  });

  const commConfigQuery = useQuery({
    queryKey: ['user', 'comm', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/comm/config')),
    staleTime: 120_000,
  });

  const currencySymbol = commConfigQuery.data?.currency_symbol ?? '¥';

  const navItems = [
    { to: '/dashboard', label: t('nav.dashboard'), icon: LayoutDashboard },
    { to: '/plans', label: t('nav.plans'), icon: CreditCard },
    { to: '/orders', label: t('nav.orders'), icon: Receipt },
    { to: '/nodes', label: t('nav.nodes'), icon: Server },
    { to: '/invites', label: t('nav.invites'), icon: Users },
    { to: '/gift-cards', label: t('nav.giftCards'), icon: Gift },
    { to: '/tickets', label: t('nav.tickets'), icon: MessageSquare },
    { to: '/knowledge', label: t('nav.knowledge'), icon: BookOpen },
    { to: '/profile', label: t('nav.profile'), icon: UserCog },
  ] as const;

  const handleLogout = () => {
    logout();
    void navigate({ to: '/login' });
  };

  const isActivePath = (target: string) =>
    pathname === target || pathname.startsWith(`${target}/`);

  return (
    <div className="min-h-dvh flex bg-background text-foreground">
      {/* Desktop Sidebar */}
      <aside className="hidden lg:flex lg:w-60 lg:shrink-0 lg:flex-col border-r border-border bg-surface">
        <div className="flex h-15 items-center gap-2.5 border-b border-border px-5">
          <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand text-brand-fg">
            <Shield className="h-4 w-4" />
          </div>
          <span className="text-base font-semibold tracking-tight">Xboard</span>
        </div>

        <nav className="flex-1 space-y-0.5 px-3 py-4">
          {navItems.map((item) => {
            const Icon = item.icon;
            const active = isActivePath(item.to);
            return (
              <Link
                key={item.to}
                to={item.to}
                className={cn(
                  'flex items-center gap-3 rounded-lg px-3 py-2 text-sm font-medium transition-colors duration-150',
                  active
                    ? 'bg-brand-soft text-brand'
                    : 'text-secondary hover:bg-subtle hover:text-foreground',
                )}
              >
                <Icon className="h-4 w-4 shrink-0" />
                <span>{item.label}</span>
              </Link>
            );
          })}
        </nav>

        <div className="border-t border-border p-3">
          {userQuery.data && (
            <div className="mb-2 px-3 py-1.5 text-xs text-secondary truncate">
              {userQuery.data.email}
            </div>
          )}
          <button
            type="button"
            onClick={handleLogout}
            className="flex w-full items-center gap-3 rounded-lg px-3 py-2 text-sm font-medium text-secondary hover:bg-subtle hover:text-danger transition-colors duration-150 cursor-pointer"
          >
            <LogOut className="h-4 w-4" />
            <span>{t('nav.logout')}</span>
          </button>
        </div>
      </aside>

      {/* Mobile Drawer */}
      {mobileOpen && (
        <div className="fixed inset-0 z-50 lg:hidden">
          <div
            className="fixed inset-0 bg-black/50"
            onClick={() => setMobileOpen(false)}
          />
          <aside className="fixed inset-y-0 left-0 z-50 flex w-64 flex-col border-r border-border bg-surface">
            <div className="flex h-14 items-center justify-between border-b border-border px-4">
              <span className="text-base font-semibold">Xboard</span>
              <Button variant="ghost" size="icon" onClick={() => setMobileOpen(false)}>
                <X className="h-4 w-4" />
              </Button>
            </div>
            <nav className="flex-1 space-y-0.5 p-3 overflow-y-auto">
              {navItems.map((item) => {
                const Icon = item.icon;
                const active = isActivePath(item.to);
                return (
                  <Link
                    key={item.to}
                    to={item.to}
                    onClick={() => setMobileOpen(false)}
                    className={cn(
                      'flex items-center gap-3 rounded-lg px-3 py-2 text-sm font-medium transition-colors duration-150',
                      active
                        ? 'bg-brand-soft text-brand'
                        : 'text-secondary hover:bg-subtle hover:text-foreground',
                    )}
                  >
                    <Icon className="h-4 w-4 shrink-0" />
                    <span>{item.label}</span>
                  </Link>
                );
              })}
            </nav>
            <div className="border-t border-border p-3">
              <button
                type="button"
                onClick={handleLogout}
                className="flex w-full items-center gap-3 rounded-lg px-3 py-2 text-sm font-medium text-secondary hover:bg-subtle hover:text-danger transition-colors duration-150"
              >
                <LogOut className="h-4 w-4" />
                <span>{t('nav.logout')}</span>
              </button>
            </div>
          </aside>
        </div>
      )}

      {/* Main Content Area */}
      <div className="flex flex-1 flex-col min-w-0">
        <header className="sticky top-0 z-30 flex h-15 items-center justify-between border-b border-border bg-surface/95 backdrop-blur-xs px-4 sm:px-6">
          <div className="flex items-center gap-3">
            <Button
              variant="ghost"
              size="icon"
              className="lg:hidden"
              onClick={() => setMobileOpen(true)}
              aria-label="Open navigation"
            >
              <Menu className="h-5 w-5" />
            </Button>
            <span className="text-base font-semibold lg:hidden">Xboard</span>
          </div>

          <div className="flex items-center gap-3">
            {userQuery.data && (
              <Link
                to="/invites"
                className="hidden sm:inline-flex items-center gap-1.5 rounded-lg border border-border bg-subtle/60 px-3 py-1.5 text-xs font-medium text-foreground tabular-nums hover:bg-subtle transition-colors duration-150"
              >
                <Wallet className="h-3.5 w-3.5 text-brand" />
                <span>{t('common.balance')}:</span>
                <span className="font-semibold">
                  {formatCents(userQuery.data.balance, currencySymbol)}
                </span>
              </Link>
            )}
            <TopControls />
          </div>
        </header>

        <main className="flex-1 mx-auto w-full max-w-6xl px-4 py-6 sm:px-6 sm:py-8">
          <Outlet />
        </main>
      </div>
    </div>
  );
}
