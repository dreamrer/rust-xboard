import {
  ScrollArea,
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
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
import { useQuery } from '@tanstack/react-query';
import { Link, Outlet, useNavigate, useRouterState } from '@tanstack/react-router';
import {
  BookOpen,
  Bot,
  CreditCard,
  Gift,
  LayoutDashboard,
  LogOut,
  MessageSquare,
  Receipt,
  Server,
  UserCog,
  Users,
} from 'lucide-react';
import { Suspense, useEffect, useRef } from 'react';
import { apiClient, unwrapEnvelope } from '@/api/client';
import { AppBackdrop } from '@/components/ui/backdrop';
import { formatCents } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useAuth } from '@/providers/auth';
import { useI18n } from '@/providers/i18n';
import { TopControls } from './TopControls';

/** Height of the glass toolbar the content scrolls under (keep in sync with `AiAssistantPage`). */
const TOOLBAR_DEPTH = 64;

function BrandLogo() {
  return (
    <div className="flex h-8.5 w-8.5 items-center justify-center rounded-xl bg-brand text-brand-fg shadow-[0_2px_10px_-2px_rgba(2,132,199,0.5)]">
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

export function AppShell() {
  return (
    <SidebarProvider className="xb-app" breakpoint={1024}>
      <AppBackdrop />
      <AppShellFrame />
    </SidebarProvider>
  );
}

function AppShellFrame() {
  const { t } = useI18n();
  const { logout } = useAuth();
  const navigate = useNavigate();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const { isMobile, setOpenMobile } = useSidebar();
  const scrollRef = useRef<HTMLDivElement>(null);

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

  const navGroups = [
    [
      { to: '/dashboard', label: t('nav.dashboard'), icon: LayoutDashboard },
      { to: '/plans', label: t('nav.plans'), icon: CreditCard },
      { to: '/nodes', label: t('nav.nodes'), icon: Server },
    ],
    [
      { to: '/orders', label: t('nav.orders'), icon: Receipt },
      { to: '/invites', label: t('nav.invites'), icon: Users },
      { to: '/gift-cards', label: t('nav.giftCards'), icon: Gift },
    ],
    [
      { to: '/tickets', label: t('nav.tickets'), icon: MessageSquare },
      { to: '/knowledge', label: t('nav.knowledge'), icon: BookOpen },
      { to: '/ai', label: t('nav.ai'), icon: Bot },
      { to: '/profile', label: t('nav.profile'), icon: UserCog },
    ],
  ] as const;

  const isActivePath = (target: string) =>
    pathname === target || pathname.startsWith(`${target}/`);
  const isAiFullBleed = isActivePath('/ai');
  const activeNav = navGroups.flat().find((item) => isActivePath(item.to));

  // The window no longer scrolls (the inset does), so start each page at its top.
  useEffect(() => {
    scrollRef.current?.scrollTo({ top: 0 });
  }, [pathname]);

  const closeOnMobile = () => {
    if (isMobile) setOpenMobile(false);
  };

  const handleLogout = () => {
    logout();
    void navigate({ to: '/login' });
  };

  const userEmail = userQuery.data?.email ?? '';
  const avatarInitial = userEmail ? userEmail.charAt(0).toUpperCase() : 'U';

  return (
    <>
      <Sidebar aria-label="Xboard">
        <SidebarHeader>
          <div className="flex items-center gap-3 px-2 py-1.5">
            <BrandLogo />
            <span className="font-[var(--font-display)] text-lg font-bold tracking-tight">Xboard</span>
          </div>
        </SidebarHeader>

        <SidebarContent>
          {navGroups.map((group, groupIdx) => (
            <SidebarGroup key={group[0].to}>
              {groupIdx > 0 && <SidebarSeparator />}
              <SidebarGroupContent>
                <SidebarMenu>
                  {group.map((item) => {
                    const Icon = item.icon;
                    return (
                      <SidebarMenuItem key={item.to}>
                        <SidebarMenuButton
                          isActive={isActivePath(item.to)}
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
            {userQuery.data && (
              <SidebarMenuItem>
                <SidebarMenuButton
                  size="lg"
                  isActive={false}
                  render={<Link to="/profile" onClick={closeOnMobile} />}
                >
                  <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-brand/15 text-xs font-semibold text-brand">
                    {avatarInitial}
                  </span>
                  <span className="min-w-0 flex-1 text-start">
                    <span className="block truncate text-xs font-medium">{userEmail}</span>
                    <span className="block text-xs text-secondary tabular-nums">
                      {formatCents(userQuery.data.balance, currencySymbol)}
                    </span>
                  </span>
                </SidebarMenuButton>
              </SidebarMenuItem>
            )}
            <SidebarMenuItem>
              <SidebarMenuButton onClick={handleLogout}>
                <LogOut aria-hidden="true" />
                <span>{t('nav.logout')}</span>
              </SidebarMenuButton>
            </SidebarMenuItem>
          </SidebarMenu>
        </SidebarFooter>
      </Sidebar>

      <SidebarInset>
        <Toolbar
          aria-label={activeNav?.label ?? 'Xboard'}
          className="px-3 sm:px-5"
          style={{ position: 'absolute', inset: '0 0 auto', height: TOOLBAR_DEPTH, zIndex: 1 }}
          items={[
            <SidebarTrigger key="trigger" aria-label="Toggle navigation" />,
            <ToolbarTitle key="title" title={activeNav?.label ?? 'Xboard'} />,
            'spacer',
            <TopControls key="controls" />,
          ]}
        />
        <ScrollArea ref={scrollRef} bar={TOOLBAR_DEPTH} className="xb-app-scroll">
          <div
            className={cn(
              'w-full',
              isAiFullBleed ? 'flex min-h-0 flex-col' : 'mx-auto max-w-6xl px-4 pt-2 pb-8 sm:px-7',
            )}
          >
            <Suspense
              fallback={
                <div className="flex justify-center py-16">
                  <Spinner aria-label={t('common.loading')} />
                </div>
              }
            >
              <Outlet />
            </Suspense>
          </div>
        </ScrollArea>
      </SidebarInset>
    </>
  );
}
