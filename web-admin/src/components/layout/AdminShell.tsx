import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarSeparator,
  SidebarTrigger,
  Spinner,
  Toolbar,
  ToolbarTitle,
  useSidebar,
} from 'glisse';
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
  LogOut,
  MessageSquare,
  Moon,
  Package,
  Receipt,
  Server,
  Settings,
  Sun,
  Users,
} from 'lucide-react';
import { Suspense } from 'react';
import { getSecurePath } from '@/api/client';
import { AppBackdrop } from '@/components/ui/backdrop';
import { Button } from '@/components/ui/button';
import { useAdminAuth } from '@/providers/auth';
import { useTheme } from '@/providers/theme';
import { Glass } from "glisse";

const TOOLBAR_HEIGHT = 64;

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
  return (
    <SidebarProvider className="xb-app" breakpoint={1024}>
      <AppBackdrop />
      <AdminShellFrame />
    </SidebarProvider>
  );
}

function AdminShellFrame() {
  const { session, logout } = useAdminAuth();
  const { theme, toggleTheme } = useTheme();
  const navigate = useNavigate();
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const { isMobile, setOpenMobile } = useSidebar();
  const securePath = getSecurePath();

  const isActive = (target: string) => {
    const cleanPath = pathname.replace(new RegExp(`^/${securePath}`), '') || '/';
    if (target === '/nodes') return cleanPath === target;
    return cleanPath === target || cleanPath.startsWith(`${target}/`);
  };

  const activeEntry = NAV_GROUPS.flatMap((group) =>
    group.items.filter((item) => isActive(item.to)).map((item) => ({
      groupLabel: group.label,
      itemLabel: item.label,
    })),
  )[0];

  const closeOnMobile = () => {
    if (isMobile) setOpenMobile(false);
  };

  const handleLogout = () => {
    logout();
    void navigate({ to: '/login' });
  };

  const adminInitial = session?.email ? session.email.charAt(0).toUpperCase() : 'A';

  return (
    <>
      <Sidebar aria-label="管理后台导航">
        <SidebarHeader>
          <div className="flex items-center gap-3 px-2 py-1.5">
            <AdminLogo />
            <span className="font-[var(--font-display)] text-sm font-bold leading-tight">Xboard Admin</span>
          </div>
        </SidebarHeader>

        <SidebarContent>
          {NAV_GROUPS.map((group, index) => (
            <SidebarGroup key={group.label}>
              {index > 0 && <SidebarSeparator />}
              <SidebarGroupLabel>{group.label}</SidebarGroupLabel>
              <SidebarGroupContent>
                <SidebarMenu>
                  {group.items.map((item) => {
                    const Icon = item.icon;
                    return (
                      <SidebarMenuItem key={item.to}>
                        <SidebarMenuButton
                          isActive={isActive(item.to)}
                          tooltip={item.label}
                          render={<Link to={item.to} onClick={closeOnMobile} />}
                        >
                          <Icon aria-hidden="true" />
                          <span>{item.label}</span>
                        </SidebarMenuButton>
                      </SidebarMenuItem>
                    );
                  })}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          ))}
        </SidebarContent>

        <SidebarFooter>
          <SidebarMenu>
            {session?.email && (
              <SidebarMenuItem>
                <Glass variant="regular" className="flex items-center gap-2.5 rounded-xl px-3 py-2">
                  <div className="flex h-7.5 w-7.5 shrink-0 items-center justify-center rounded-lg bg-brand/15 text-xs font-bold text-brand">
                    {adminInitial}
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-xs font-medium">{session.email}</div>
                    <div className="text-[11px] text-muted">Administrator</div>
                  </div>
                </Glass>
              </SidebarMenuItem>
            )}
            <SidebarMenuItem>
              <SidebarMenuButton onClick={handleLogout}>
                <LogOut aria-hidden="true" />
                <span>退出管理后台</span>
              </SidebarMenuButton>
            </SidebarMenuItem>
          </SidebarMenu>
        </SidebarFooter>
      </Sidebar>

      <SidebarInset>
        <div className="xb-admin-viewport" style={{ height: '100%' }}>
          <div
            className="xb-app-scroll"
            style={{ paddingTop: TOOLBAR_HEIGHT }}
            onScroll={({ currentTarget }) => {
              const scrolled = currentTarget.scrollTop > 0;
              if (currentTarget.hasAttribute('data-scrolled') !== scrolled) {
                currentTarget.toggleAttribute('data-scrolled', scrolled);
              }
            }}
          >
            <div className="mx-auto w-full max-w-7xl px-4 py-6 sm:px-7 sm:py-7">
              <Suspense
                fallback={
                  <div className="flex justify-center py-16">
                    <Spinner aria-label="正在加载" />
                  </div>
                }
              >
                <Outlet />
              </Suspense>
            </div>
          </div>
          <div aria-hidden="true" className="xb-admin-scroll-edge" style={{ height: TOOLBAR_HEIGHT }}>
            <span />
            <span />
            <span />
            <span />
          </div>
        </div>
        <Toolbar
          aria-label={activeEntry?.itemLabel ?? '管理后台'}
          className="px-3 sm:px-5"
          style={{ position: 'absolute', inset: '0 0 auto', height: TOOLBAR_HEIGHT, zIndex: 1 }}
          items={[
            <SidebarTrigger key="trigger" aria-label="打开导航" />,
            activeEntry ? (
              <ToolbarTitle key="title" title={`${activeEntry.groupLabel} / ${activeEntry.itemLabel}`} />
            ) : null,
            'spacer',
            <Button
              key="theme"
              type="button"
              variant="outline"
              size="icon"
              onClick={toggleTheme}
              aria-label={theme === 'dark' ? '切换亮色主题' : '切换暗色主题'}
              icon={theme === 'dark' ? <Sun /> : <Moon />}
            />,
          ]}
        />
      </SidebarInset>
    </>
  );
}
