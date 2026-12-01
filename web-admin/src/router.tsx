import {
  createRootRoute,
  createRoute,
  createRouter,
  Outlet,
  redirect,
  useNavigate,
} from '@tanstack/react-router';
import { useEffect } from 'react';
import { readStoredAdminAuth } from '@/api/client';
import { AdminShell } from '@/components/layout/AdminShell';
import { ContentPage } from '@/pages/ContentPage';
import { DashboardPage } from '@/pages/DashboardPage';
import { LoginPage } from '@/pages/LoginPage';
import { MarketingPage } from '@/pages/MarketingPage';
import { NodeGroupsPage } from '@/pages/NodeGroupsPage';
import { NodeMachinesPage } from '@/pages/NodeMachinesPage';
import { NodeRoutesPage } from '@/pages/NodeRoutesPage';
import { NodesPage } from '@/pages/NodesPage';
import { OrdersPage } from '@/pages/OrdersPage';
import { PaymentsPage } from '@/pages/PaymentsPage';
import { PlansPage } from '@/pages/PlansPage';
import { SettingsPage } from '@/pages/SettingsPage';
import { SystemPage } from '@/pages/SystemPage';
import { TicketsPage } from '@/pages/TicketsPage';
import { UsersPage } from '@/pages/UsersPage';
import { useAdminAuth } from '@/providers/auth';

const rootRoute = createRootRoute({
  component: () => <Outlet />,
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
  component: LoginPage,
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
  component: DashboardPage,
});

const nodesRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes',
  component: NodesPage,
});

const nodeGroupsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes/groups',
  component: NodeGroupsPage,
});

const nodeRoutesRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes/routes',
  component: NodeRoutesPage,
});

const nodeMachinesRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/nodes/machines',
  component: NodeMachinesPage,
});

const plansRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/plans',
  component: PlansPage,
});

const usersRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/users',
  component: UsersPage,
});

const ordersRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/orders',
  component: OrdersPage,
});

const marketingRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/marketing',
  component: MarketingPage,
});

const paymentsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/payments',
  component: PaymentsPage,
});

const ticketsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/tickets',
  component: TicketsPage,
});

const contentRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/content',
  component: ContentPage,
});

const settingsRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/settings',
  component: SettingsPage,
});

const systemRoute = createRoute({
  getParentRoute: () => adminLayoutRoute,
  path: '/system',
  component: SystemPage,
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
  defaultPreload: 'intent',
});

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}
