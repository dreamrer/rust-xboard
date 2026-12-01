import { Link, Outlet, useNavigate, useRouterState } from '@tanstack/react-router';
import {
  Activity,
  BookOpen,
  Cpu,
  CreditCard,
  Gift,
  GitBranch,
  KeyRound,
  LayoutDashboard,
  LogOut,
  Menu,
  MessageSquare,
  Moon,
  Package,
  Receipt,
  Server,
  Settings,
  Shield,
  Sun,
  Users,
  X,
} from 'lucide-react';
import { useState } from 'react';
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
      { to: '/settings', label: '系统全局设置', icon: Settings },
      { to: '/system', label: '监控与审计日志', icon: Activity },
    ],
  },
] as const;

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

  const handleLogout = () => {
    logout();
    void navigate({ to: '/login' });
  };

  const renderNav = (onItemClick?: () => void) => (
    <nav className="flex-1 space-y-5 overflow-y-auto px-3 py-4">
      {NAV_GROUPS.map((group) => (
        <div key={group.label} className="space-y-1">
          <div className="px-3 text-[11px] font-semibold tracking-wider text-muted uppercase">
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
                  'flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium transition-colors duration-150',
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
        </div>
      ))}
    </nav>
  );

  return (
    <div className="min-h-dvh flex bg-background text-foreground">
      {/* Desktop Sidebar */}
      <aside className="hidden lg:flex lg:w-62 lg:shrink-0 lg:flex-col border-r border-border bg-surface">
        <div className="flex h-14 items-center gap-2.5 border-b border-border px-4">
          <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand text-brand-fg">
            <Shield className="h-4 w-4" />
          </div>
          <div className="min-w-0">
            <div className="text-sm font-semibold leading-tight">Xboard Admin</div>
            <div className="truncate font-mono text-[11px] text-muted">/{securePath}</div>
          </div>
        </div>

        {renderNav()}

        <div className="border-t border-border p-3">
          {session?.email && (
            <div className="mb-1.5 truncate px-3 text-xs text-secondary">{session.email}</div>
          )}
          <button
            type="button"
            onClick={handleLogout}
            className="flex w-full items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium text-secondary hover:bg-subtle hover:text-danger transition-colors duration-150 cursor-pointer"
          >
            <LogOut className="h-4 w-4" />
            <span>退出管理后台</span>
          </button>
        </div>
      </aside>

      {/* Mobile Drawer */}
      {mobileOpen && (
        <div className="fixed inset-0 z-50 lg:hidden">
          <div className="fixed inset-0 bg-black/50" onClick={() => setMobileOpen(false)} />
          <aside className="fixed inset-y-0 left-0 z-50 flex w-64 flex-col border-r border-border bg-surface">
            <div className="flex h-14 items-center justify-between border-b border-border px-4">
              <span className="text-sm font-semibold">Xboard Admin</span>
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
        <header className="sticky top-0 z-30 flex h-14 items-center justify-between border-b border-border bg-surface/95 backdrop-blur-xs px-4 sm:px-6">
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
            <span className="text-sm font-semibold lg:hidden">Xboard Admin</span>
          </div>

          <div className="flex items-center gap-2.5">
            <span className="hidden sm:inline-flex items-center rounded-md border border-border bg-subtle px-2.5 py-1 font-mono text-xs text-secondary">
              API: /api/v2/{securePath}
            </span>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={toggleTheme}
              aria-label="切换亮暗主题"
            >
              {theme === 'dark' ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
            </Button>
          </div>
        </header>

        <main className="flex-1 mx-auto w-full max-w-7xl px-4 py-6 sm:px-6">
          <Outlet />
        </main>
      </div>
    </div>
  );
}
