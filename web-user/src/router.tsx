import {
  createRootRoute,
  createRoute,
  createRouter,
  Outlet,
  redirect,
  useNavigate,
} from '@tanstack/react-router';
import { useEffect } from 'react';
import { readStoredAuth } from '@/api/client';
import { AppShell } from '@/components/layout/AppShell';
import { DashboardPage } from '@/pages/DashboardPage';
import { ForgotPasswordPage } from '@/pages/ForgotPasswordPage';
import { GiftCardsPage } from '@/pages/GiftCardsPage';
import { InvitesPage } from '@/pages/InvitesPage';
import { KnowledgePage } from '@/pages/KnowledgePage';
import { LoginPage } from '@/pages/LoginPage';
import { NodesPage } from '@/pages/NodesPage';
import { OrderDetailPage } from '@/pages/OrderDetailPage';
import { OrdersPage } from '@/pages/OrdersPage';
import { PlansPage } from '@/pages/PlansPage';
import { ProfilePage } from '@/pages/ProfilePage';
import { RegisterPage } from '@/pages/RegisterPage';
import { TicketDetailPage } from '@/pages/TicketDetailPage';
import { TicketsPage } from '@/pages/TicketsPage';
import { useAuth } from '@/providers/auth';

const rootRoute = createRootRoute({
  component: () => <Outlet />,
});

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/',
  beforeLoad: () => {
    const authed = Boolean(readStoredAuth()?.authData);
    throw redirect({ to: authed ? '/dashboard' : '/login' });
  },
});

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/login',
  beforeLoad: () => {
    const params = new URLSearchParams(window.location.search);
    if (!params.get('verify') && readStoredAuth()?.authData) {
      throw redirect({ to: '/dashboard' });
    }
  },
  component: LoginPage,
});

const registerRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/register',
  component: RegisterPage,
});

const forgotPasswordRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/forgot-password',
  component: ForgotPasswordPage,
});

function ProtectedAppLayout() {
  const { isAuthenticated } = useAuth();
  const navigate = useNavigate();

  useEffect(() => {
    if (!isAuthenticated) {
      void navigate({ to: '/login' });
    }
  }, [isAuthenticated, navigate]);

  if (!isAuthenticated) {
    return null;
  }

  return <AppShell />;
}

const appLayoutRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: 'app',
  beforeLoad: () => {
    if (!readStoredAuth()?.authData) {
      throw redirect({ to: '/login' });
    }
  },
  component: ProtectedAppLayout,
});

const dashboardRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/dashboard',
  component: DashboardPage,
});

const plansRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/plans',
  component: PlansPage,
});

const ordersRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/orders',
  component: OrdersPage,
});

function OrderDetailRouteView() {
  const { tradeNo } = orderDetailRoute.useParams();
  return <OrderDetailPage tradeNo={tradeNo} />;
}

const orderDetailRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/orders/$tradeNo',
  component: OrderDetailRouteView,
});

const nodesRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/nodes',
  component: NodesPage,
});

const invitesRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/invites',
  component: InvitesPage,
});

const giftCardsRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/gift-cards',
  component: GiftCardsPage,
});

const ticketsRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/tickets',
  component: TicketsPage,
});

function TicketDetailRouteView() {
  const { ticketId } = ticketDetailRoute.useParams();
  const parsed = Number.parseInt(ticketId, 10);
  return <TicketDetailPage ticketId={Number.isFinite(parsed) ? parsed : 0} />;
}

const ticketDetailRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/tickets/$ticketId',
  component: TicketDetailRouteView,
});

const knowledgeRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/knowledge',
  component: KnowledgePage,
});

const profileRoute = createRoute({
  getParentRoute: () => appLayoutRoute,
  path: '/profile',
  component: ProfilePage,
});

const routeTree = rootRoute.addChildren([
  indexRoute,
  loginRoute,
  registerRoute,
  forgotPasswordRoute,
  appLayoutRoute.addChildren([
    dashboardRoute,
    plansRoute,
    ordersRoute,
    orderDetailRoute,
    nodesRoute,
    invitesRoute,
    giftCardsRoute,
    ticketsRoute,
    ticketDetailRoute,
    knowledgeRoute,
    profileRoute,
  ]),
]);

export const router = createRouter({
  routeTree,
  defaultPreload: 'intent',
});

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}
