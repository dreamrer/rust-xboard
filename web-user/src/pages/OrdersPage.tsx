import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { ArrowRight, XCircle } from 'lucide-react';
import { useState } from 'react';
import { ApiRequestError, apiClient, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { formatCents, formatDateTime } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

const STATUS_FILTERS: readonly (number | null)[] = [null, 0, 1, 3, 2] as const;

function statusBadgeClass(status: number): string {
  switch (status) {
    case 0:
      return 'bg-warning/15 text-warning';
    case 1:
      return 'bg-brand-soft text-brand';
    case 3:
      return 'bg-success/15 text-success';
    default:
      return 'bg-subtle text-secondary';
  }
}

export function OrdersPage() {
  const { t } = useI18n();
  const toast = useToast();
  const queryClient = useQueryClient();
  const [statusFilter, setStatusFilter] = useState<number | null>(null);

  const commConfigQuery = useQuery({
    queryKey: ['user', 'comm', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/comm/config')),
    staleTime: 120_000,
  });

  const ordersQuery = useQuery({
    queryKey: ['user', 'orders', statusFilter],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v1/user/order/fetch', {
          params: {
            query: statusFilter !== null ? { status: statusFilter } : undefined,
          },
        }),
      ),
  });

  const cancelMutation = useMutation({
    mutationFn: async (tradeNo: string) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/order/cancel', {
          body: { trade_no: tradeNo },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['user', 'orders'] });
      void queryClient.invalidateQueries({ queryKey: ['user', 'stat'] });
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'),
      );
    },
  });

  const currencySymbol = commConfigQuery.data?.currency_symbol ?? '¥';
  const orders = ordersQuery.data ?? [];

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <h1 className="text-xl font-semibold text-foreground">{t('order.title')}</h1>

        <div className="flex flex-wrap items-center gap-1.5">
          {STATUS_FILTERS.map((st) => {
            const active = statusFilter === st;
            return (
              <button
                key={st === null ? 'all' : st}
                type="button"
                onClick={() => setStatusFilter(st)}
                className={cn(
                  'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
                  active
                    ? 'bg-brand text-brand-fg'
                    : 'border border-border bg-surface text-secondary hover:text-foreground',
                )}
              >
                {st === null ? t('common.all') : t(`order.status.${st}`)}
              </button>
            );
          })}
        </div>
      </div>

      {ordersQuery.isLoading ? (
        <div className="rounded-xl border border-border bg-surface p-8 text-sm text-secondary">
          {t('common.loading')}
        </div>
      ) : orders.length === 0 ? (
        <div className="rounded-xl border border-border bg-surface p-10 text-center text-sm text-secondary">
          {t('common.empty')}
        </div>
      ) : (
        <div className="overflow-hidden rounded-xl border border-border bg-surface">
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm">
              <thead>
                <tr className="border-b border-border bg-subtle/40 text-xs font-medium text-secondary">
                  <th className="px-4 py-3">{t('order.tradeNo')}</th>
                  <th className="px-4 py-3">{t('dash.currentPlan')}</th>
                  <th className="px-4 py-3">{t('order.period')}</th>
                  <th className="px-4 py-3">{t('order.amount')}</th>
                  <th className="px-4 py-3">{t('order.status')}</th>
                  <th className="px-4 py-3">{t('order.createdAt')}</th>
                  <th className="px-4 py-3 text-right">{t('common.actions')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border tabular-nums">
                {orders.map((order) => (
                  <tr key={order.trade_no} className="hover:bg-subtle/30 transition-colors duration-150">
                    <td className="px-4 py-3.5 font-mono text-xs text-foreground">
                      {order.trade_no}
                    </td>
                    <td className="px-4 py-3.5 font-medium text-foreground">
                      <span>{order.plan?.name ?? `#${order.plan_id}`}</span>
                      <span className="ml-2 rounded bg-subtle px-1.5 py-0.5 text-[11px] font-normal text-secondary">
                        {t(`order.type.${order.type}`)}
                      </span>
                    </td>
                    <td className="px-4 py-3.5 text-secondary">
                      {t(`plan.period.${order.period}`)}
                    </td>
                    <td className="px-4 py-3.5 font-semibold text-foreground">
                      {formatCents(order.total_amount, currencySymbol)}
                    </td>
                    <td className="px-4 py-3.5">
                      <span
                        className={cn(
                          'inline-flex rounded-md px-2 py-0.5 text-xs font-medium',
                          statusBadgeClass(order.status),
                        )}
                      >
                        {t(`order.status.${order.status}`)}
                      </span>
                    </td>
                    <td className="px-4 py-3.5 text-xs text-secondary">
                      {formatDateTime(order.created_at)}
                    </td>
                    <td className="px-4 py-3.5 text-right">
                      <div className="inline-flex items-center gap-2">
                        <Button asChild variant="outline" size="sm">
                          <Link
                            to="/orders/$tradeNo"
                            params={{ tradeNo: order.trade_no }}
                          >
                            <span>{t('order.viewDetail')}</span>
                            <ArrowRight className="h-3.5 w-3.5" />
                          </Link>
                        </Button>
                        {order.status === 0 && (
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            disabled={cancelMutation.isPending}
                            onClick={() => cancelMutation.mutate(order.trade_no)}
                          >
                            <XCircle className="h-3.5 w-3.5" />
                            <span>{t('order.cancelOrder')}</span>
                          </Button>
                        )}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}
