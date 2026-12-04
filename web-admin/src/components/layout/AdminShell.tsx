import { Link, Outlet, useNavigate, useRouterState } from '@tanstack/react-router';
import {
  Activity,
  BookOpen,
  Bot,
  Cpu,
  CreditCard,
  Gift,
  GitBranch,
  KeyRound,
  LayoutDashboard,
  Loader2,
  LogOut,
  Menu,
  MessageSquare,
  Moon,
  Package,
  Receipt,
  Server,
  Settings,
  Sun,
  Users,
  X,
} from 'lucide-react';
import { Suspense, useState } from 'react';
import { getSecurePath } from '@/api/client';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { useAdminAuth } from '@/providers/auth';
import { useTheme } from '@/providers/theme';

interface NavGroup {
  label: string;
  items: {
    to: string;
    label: string;
    icon: typeof LayoutDashboard;
  }[];
}

const NAV_GROUPS: readonly NavGroup[] = [
  {
    label: '核心概览',
    items: [{ to: '/dashboard', label: '数据概览', icon: LayoutDashboard }],
  },
  {
    label: '节点中心',
    items: [
      { to: '/nodes', label: '节点管理', icon: Server },
      { to: '/nodes/groups', label: '权限组管理', icon: KeyRound },
      { to: '/nodes/routes', label: '路由规则', icon: GitBranch },
      { to: '/nodes/machines', label: '节点机器托管', icon: Cpu },
    ],
  },
  {
    label: '财务与商业',
    items: [
      { to: '/plans', label: '套餐管理', icon: Package },
      { to: '/users', label: '用户管理', icon: Users },
      { to: '/orders', label: '订单流水', icon: Receipt },
      { to: '/marketing', label: '优惠券与礼品卡', icon: Gift },
      { to: '/payments', label: '支付网关配置', icon: CreditCard },
    ],
  },
  {
    label: '运营与安全',
    items: [
      { to: '/tickets', label: '工单回复台', icon: MessageSquare },
      { to: '/content', label: '公告与知识库', icon: BookOpen },
      { to: '/ai', label: 'AI 助手配置', icon: Bot },
      { to: '/settings', label: '系统全局设置', icon: Settings },
      { to: '/system', label: '监控与审计日志', icon: Activity },
    ],
  },
] as const;

function AdminLogo() {
  return (
    <div className="flex h-8.5 w-8.5 shrink-0 items-center justify-center rounded-xl bg-brand text-brand-fg shadow-[0_2px_10px_-2px_rgba(37,99,235,0.5)]">
      <svg viewBox="0 0 24 24" fill="none" className="h-4.5 w-4.5" aria-hidden="true">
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
  );
}

export function AdminShell() {
  const { session, logout } = useAdminAuth();
  const { theme, toggleTheme } = useTheme();
  const navigate = useNavigate();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const [mobileOpen, setMobileOpen] = useState(false);

  const securePath = getSecurePath();

  const isActive = (target: string) => {
    const cleanPath = pathname.replace(new RegExp(`^/${securePath}`), '') || '/';
    if (target === '/nodes') {
      return cleanPath === '/nodes';
    }
    return cleanPath === target || cleanPath.startsWith(`${target}/`);
  };

  const activeEntry = (() => {
    for (const group of NAV_GROUPS) {
      for (const item of group.items) {
        if (isActive(item.to)) {
          return { groupLabel: group.label, itemLabel: item.label };
        }
      }
    }
    return null;
  })();

  const handleLogout = () => {
    logout();
    void navigate({ to: '/login' });
  };

  const adminInitial = session?.email ? session.email.charAt(0).toUpperCase() : 'A';

  const renderNav = (onItemClick?: () => void) => (
    <nav className="flex-1 space-y-5 overflow-y-auto px-3 py-4">
      {NAV_GROUPS.map((group) => (
        <div key={group.label} className="space-y-1">
          <div className="px-3.5 pb-0.5 text-xs font-medium text-muted">
            {group.label}
          </div>
          {group.items.map((item) => {
            const Icon = item.icon;
            const active = isActive(item.to);
            return (
              <Link
                key={item.to}
                to={item.to}
                onClick={onItemClick}
                className={cn(
                  'group relative flex items-center gap-2.5 rounded-xl px-3.5 py-2 text-sm font-medium transition-[background-color,color] duration-180 ease-[cubic-bezier(0.22,1,0.36,1)]',
                  active
                    ? 'bg-brand-soft text-brand font-semibold'
                    : 'text-secondary hover:bg-subtle/85 hover:text-foreground',
                )}
              >
                {active && (
                  <span className="absolute left-0 top-1/2 h-4.5 w-1 -translate-y-1/2 rounded-r-full bg-brand" />
                )}
                <Icon
                  className={cn(
                    'h-4 w-4 shrink-0 transition-colors duration-180',
                    active ? 'text-brand' : 'text-muted group-hover:text-foreground',
                  )}
                />
                <span>{item.label}</span>
              </Link>
            );
          })}
        </div>
      ))}
    </nav>
  );

  return (
    <div className="min-h-dvh flex bg-background text-foreground">
      {/* Desktop Sidebar */}
      <aside className="hidden lg:sticky lg:top-0 lg:h-dvh lg:flex lg:w-64 lg:shrink-0 lg:flex-col border-r border-border/85 bg-surface/92 backdrop-blur-md">
        <div className="flex h-15.5 items-center gap-3 border-b border-border/75 px-5">
          <AdminLogo />
          <div className="min-w-0">
            <div className="font-[var(--font-display)] text-sm font-bold leading-tight text-foreground">
              Xboard Admin
            </div>
            <div className="truncate font-mono text-xs text-muted">/{securePath}</div>
          </div>
        </div>

        {renderNav()}

        <div className="border-t border-border/75 p-3.5 space-y-2">
          {session?.email && (
            <div className="flex items-center gap-2.5 rounded-xl bg-subtle/65 px-3 py-2">
              <div className="flex h-7.5 w-7.5 shrink-0 items-center justify-center rounded-lg bg-brand/15 text-xs font-bold text-brand">
                {adminInitial}
              </div>
              <div className="min-w-0 flex-1">
                <div className="truncate text-xs font-medium text-foreground">{session.email}</div>
                <div className="text-[11px] text-muted">Administrator</div>
              </div>
            </div>
          )}
          <button
            type="button"
            onClick={handleLogout}
            className="flex w-full items-center gap-2.5 rounded-xl px-3.5 py-2 text-sm font-medium text-secondary hover:bg-danger/10 hover:text-danger transition-colors duration-150 cursor-pointer"
          >
            <LogOut className="h-4 w-4" />
            <span>退出管理后台</span>
          </button>
        </div>
      </aside>

      {/* Mobile Drawer */}
      {mobileOpen && (
        <div className="fixed inset-0 z-50 lg:hidden">
          <div
            className="fixed inset-0 bg-slate-950/55 backdrop-blur-xs"
            onClick={() => setMobileOpen(false)}
          />
          <aside className="fixed inset-y-0 left-0 z-50 flex w-68 flex-col border-r border-border bg-surface shadow-2xl">
            <div className="flex h-15 items-center justify-between border-b border-border px-4">
              <div className="flex items-center gap-2.5">
                <AdminLogo />
                <span className="font-[var(--font-display)] text-sm font-bold">Xboard Admin</span>
              </div>
              <Button variant="ghost" size="icon" onClick={() => setMobileOpen(false)}>
                <X className="h-4 w-4" />
              </Button>
            </div>
            {renderNav(() => setMobileOpen(false))}
          </aside>
        </div>
      )}

      {/* Main Content */}
      <div className="flex flex-1 flex-col min-w-0">
        <header className="sticky top-0 z-30 flex h-15.5 items-center justify-between border-b border-border/75 bg-surface/80 backdrop-blur-md px-4 sm:px-7">
          <div className="flex items-center gap-3">
            <Button
              variant="ghost"
              size="icon"
              className="lg:hidden"
              onClick={() => setMobileOpen(true)}
              aria-label="打开导航"
            >
              <Menu className="h-5 w-5" />
            </Button>
            <span className="font-[var(--font-display)] text-sm font-bold lg:hidden">
              Xboard Admin
            </span>
            {activeEntry && (
              <div className="hidden lg:flex items-center gap-2 text-sm">
                <span className="text-muted">{activeEntry.groupLabel}</span>
                <span className="text-muted">/</span>
                <span className="font-semibold text-foreground">{activeEntry.itemLabel}</span>
              </div>
            )}
          </div>

          <div className="flex items-center gap-2.5">
            <span className="hidden sm:inline-flex items-center rounded-xl border border-border/90 bg-subtle/60 px-3 py-1 font-mono text-xs text-secondary">
              /api/v2/{securePath}
            </span>
            <Button
              type="button"
              variant="outline"
              size="icon"
              onClick={toggleTheme}
              aria-label="切换亮暗主题"
            >
              {theme === 'dark' ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
            </Button>
          </div>
        </header>

        <main className="flex-1 mx-auto w-full max-w-7xl px-4 py-6 sm:px-7 sm:py-7">
          <Suspense
            fallback={
              <div className="flex justify-center py-16">
                <Loader2 className="h-5 w-5 animate-spin text-muted-foreground" />
              </div>
            }
          >
            <Outlet />
          </Suspense>
        </main>
      </div>
    </div>
  );
}
