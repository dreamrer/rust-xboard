import {
  createRootRoute,
  createRoute,
  createRouter,
  lazyRouteComponent,
  Outlet,
  redirect,
  useNavigate,
} from '@tanstack/react-router';
import { Suspense, useEffect } from 'react';
import { readStoredAdminAuth } from '@/api/client';
import { AdminShell } from '@/components/layout/AdminShell';
import { RoutePending } from '@/components/layout/RoutePending';
import { useAdminAuth } from '@/providers/auth';

const rootRoute = createRootRoute({
  component: () => (
    <Suspense fallback={<RoutePending />}>
      <Outlet />
    </Suspense>
  ),
});

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/',
  beforeLoad: () => {
    const authed = Boolean(readStoredAdminAuth()?.authData);
    throw redirect({ to: authed ? '/dashboard' : '/login' });
  },
});

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/login',
  beforeLoad: () => {
    if (readStoredAdminAuth()?.authData) {
      throw redirect({ to: '/dashboard' });
    }
  },
  component: lazyRouteComponent(() => import('@/pages/LoginPage'), 'LoginPage'),
});

function ProtectedAdminLayout() {
  const { isAuthenticated } = useAdminAuth();
  const navigate = useNavigate();

  useEffect(() => {
    if (!isAuthenticated) {
      void navigate({ to: '/login' });
    }
  }, [isAuthenticated, navigate]);

  if (!isAuthenticated) return null;
  return <AdminShell />;
}

const adminLayoutRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: 'admin',
  beforeLoad: () => {
    if (!readStoredAdminAuth()?.authData) {
      throw redirect({ to: '/login' });
    }
  },
  component: ProtectedAdminLayout,
});

const dashboardRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/dashboard',
  component: lazyRouteComponent(() => import('@/pages/DashboardPage'), 'DashboardPage'),
});

const nodesRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes',
  component: lazyRouteComponent(() => import('@/pages/NodesPage'), 'NodesPage'),
});

const nodeGroupsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes/groups',
  component: lazyRouteComponent(() => import('@/pages/NodeGroupsPage'), 'NodeGroupsPage'),
});

const nodeRoutesRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes/routes',
  component: lazyRouteComponent(() => import('@/pages/NodeRoutesPage'), 'NodeRoutesPage'),
});

const nodeMachinesRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes/machines',
  component: lazyRouteComponent(
    () => import('@/pages/NodeMachinesPage'),
    'NodeMachinesPage',
  ),
});

const plansRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/plans',
  component: lazyRouteComponent(() => import('@/pages/PlansPage'), 'PlansPage'),
});

const usersRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/users',
  component: lazyRouteComponent(() => import('@/pages/UsersPage'), 'UsersPage'),
});

const ordersRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/orders',
  component: lazyRouteComponent(() => import('@/pages/OrdersPage'), 'OrdersPage'),
});

const marketingRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/marketing',
  component: lazyRouteComponent(() => import('@/pages/MarketingPage'), 'MarketingPage'),
});

const paymentsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/payments',
  component: lazyRouteComponent(() => import('@/pages/PaymentsPage'), 'PaymentsPage'),
});

const ticketsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/tickets',
  component: lazyRouteComponent(() => import('@/pages/TicketsPage'), 'TicketsPage'),
});

const contentRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/content',
  component: lazyRouteComponent(() => import('@/pages/ContentPage'), 'ContentPage'),
});

const aiRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/ai',
  component: lazyRouteComponent(() => import('@/pages/AiSettingsPage'), 'AiSettingsPage'),
});

const settingsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/settings',
  component: lazyRouteComponent(() => import('@/pages/SettingsPage'), 'SettingsPage'),
});

const systemRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/system',
  component: lazyRouteComponent(() => import('@/pages/SystemPage'), 'SystemPage'),
});

const routeTree = rootRoute.addChildren([
  indexRoute,
  loginRoute,
  adminLayoutRoute.addChildren([
    dashboardRoute,
    nodesRoute,
    nodeGroupsRoute,
    nodeRoutesRoute,
    nodeMachinesRoute,
    plansRoute,
    usersRoute,
    ordersRoute,
    marketingRoute,
    paymentsRoute,
    ticketsRoute,
    contentRoute,
    aiRoute,
    settingsRoute,
    systemRoute,
  ]),
]);

const runtimeBasepath =
  typeof window !== 'undefined' && window.__XBOARD_SECURE_PATH__
    ? `/${window.__XBOARD_SECURE_PATH__.replace(/^\/+|\/+$/g, '')}`
    : '/';

export const router = createRouter({
  routeTree,
  basepath: runtimeBasepath,
  scrollToTopSelectors: ['.xb-app-scroll'],
  defaultPreload: 'intent',
});

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}
