import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ColumnDef } from '@tanstack/react-table';
import { CheckCircle2, Eye, Plus, Search, XCircle } from 'lucide-react';
import { type FormEvent, useMemo, useState } from 'react';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/controls';
import { DataTable } from '@/components/ui/data-table';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DrawerContent,
} from '@/components/ui/dialog';
import { Input, Select } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  formatCents,
  formatDateTime,
  PLAN_PERIOD_KEYS,
  PLAN_PERIOD_LABELS,
  parseYuanToCents,
} from '@/lib/format';
import { cn } from '@/lib/utils';
import { useToast } from '@/providers/toast';

const ORDER_STATUS_LABELS: Record<number, string> = {
  0: '待支付',
  1: '开通中',
  2: '已取消',
  3: '已完成',
  4: '已折抵',
};

const ORDER_TYPE_LABELS: Record<number, string> = {
  1: '新购',
  2: '续费',
  3: '变更',
  4: '重置包',
};

export function OrdersPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [page, setPage] = useState(1);
  const [tradeNoSearch, setTradeNoSearch] = useState('');
  const [statusFilter, setStatusFilter] = useState<string>('ALL');
  const [commissionOnly, setCommissionOnly] = useState(false);

  const [detailId, setDetailId] = useState<number | null>(null);
  const [assignOpen, setAssignOpen] = useState(false);
  const [assignEmail, setAssignEmail] = useState('');
  const [assignPlanId, setAssignPlanId] = useState('');
  const [assignPeriod, setAssignPeriod] = useState('month_price');
  const [assignTotalYuan, setAssignTotalYuan] = useState('0');

  const filters = useMemo(() => {
    const arr: Schemas['FilterItem'][] = [];
    if (tradeNoSearch.trim()) {
      arr.push({ id: 'trade_no', value: tradeNoSearch.trim() });
    }
    if (statusFilter !== 'ALL') {
      arr.push({ id: 'status', value: Number.parseInt(statusFilter, 10) });
    }
    return arr;
  }, [statusFilter, tradeNoSearch]);

  const ordersQuery = useQuery({
    queryKey: ['admin', 'orders', page, filters, commissionOnly],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/order/fetch', {
          params: { path: adminPathParams() },
          body: {
            current: page,
            page_size: 15,
            is_commission: commissionOnly ? true : null,
            filter: filters,
            sort: [{ id: 'created_at', desc: true }],
          },
        }),
      ),
  });

  const detailQuery = useQuery({
    queryKey: ['admin', 'order-detail', detailId],
    queryFn: async () => {
      if (detailId === null) throw new ApiRequestError('No order');
      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/order/detail', {
          params: { path: adminPathParams() },
          body: { id: detailId },
        }),
      );
    },
    enabled: detailId !== null,
  });

  const plansQuery = useQuery({
    queryKey: ['admin', 'plans'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/plan/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const invalidate = () => {
    void queryClient.invalidateQueries({ queryKey: ['admin', 'orders'] });
  };

  const markPaidMutation = useMutation({
    mutationFn: async (tradeNo: string) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/order/paid', {
          params: { path: adminPathParams() },
          body: { trade_no: tradeNo },
        }),
      ),
    onSuccess: () => {
      invalidate();
      toast.success('订单已手动确认收款并下发套餐权益');
    },
    onError: (err) => toast.error(err instanceof ApiRequestError ? err.message : '操作失败'),
  });

  const cancelMutation = useMutation({
    mutationFn: async (tradeNo: string) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/order/cancel', {
          params: { path: adminPathParams() },
          body: { trade_no: tradeNo },
        }),
      ),
    onSuccess: () => {
      invalidate();
      toast.success('订单已取消');
    },
  });

  const updateCommissionMutation = useMutation({
    mutationFn: async ({ tradeNo, status }: { tradeNo: string; status: number }) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/order/update', {
          params: { path: adminPathParams() },
          body: { trade_no: tradeNo, commission_status: status },
        }),
      ),
    onSuccess: () => {
      invalidate();
      toast.success('佣金审核状态已更新');
    },
  });

  const assignMutation = useMutation({
    mutationFn: async () => {
      const cents = parseYuanToCents(assignTotalYuan) ?? 0;
      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/order/assign', {
          params: { path: adminPathParams() },
          body: {
            email: assignEmail.trim(),
            plan_id: Number.parseInt(assignPlanId, 10),
            period: assignPeriod,
            total_amount: cents,
          },
        }),
      );
    },
    onSuccess: (tradeNo) => {
      setAssignOpen(false);
      invalidate();
      toast.success(`手动派单已创建：${tradeNo}`);
    },
    onError: (err) => toast.error(err instanceof ApiRequestError ? err.message : '派单失败'),
  });

  const handleAssignSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!assignEmail.trim() || !assignPlanId) return;
    assignMutation.mutate();
  };

  const columns = useMemo<ColumnDef<Schemas['AdminOrderItemDto']>[]>(
    () => [
      {
        accessorKey: 'trade_no',
        header: '订单号',
        cell: ({ row }) => (
          <span className="font-mono text-xs font-medium text-foreground">
            {row.original.trade_no}
          </span>
        ),
      },
      {
        accessorKey: 'user_id',
        header: '用户 ID',
        cell: ({ row }) => <span className="font-mono text-xs">#{row.original.user_id}</span>,
      },
      {
        id: 'plan',
        header: '套餐 / 周期',
        cell: ({ row }) => (
          <div className="text-xs">
            <span className="font-medium text-foreground">
              {row.original.plan?.name ?? `#${row.original.plan_id}`}
            </span>
            <span className="ml-1.5 text-secondary">
              ({PLAN_PERIOD_LABELS[row.original.period] ?? row.original.period} ·{' '}
              {ORDER_TYPE_LABELS[row.original.type] ?? row.original.type})
            </span>
          </div>
        ),
      },
      {
        accessorKey: 'total_amount',
        header: '实付金额',
        cell: ({ row }) => (
          <span className="font-semibold text-foreground">
            {formatCents(row.original.total_amount)}
          </span>
        ),
      },
      {
        accessorKey: 'commission_balance',
        header: '邀请返佣',
        cell: ({ row }) =>
          row.original.commission_balance > 0 ? (
            <div className="flex items-center gap-1.5 text-xs">
              <span className="text-success font-medium">
                {formatCents(row.original.commission_balance)}
              </span>
              {row.original.commission_status === 0 && (
                <button
                  type="button"
                  onClick={() =>
                    updateCommissionMutation.mutate({
                      tradeNo: row.original.trade_no,
                      status: 1,
                    })
                  }
                  className="rounded bg-brand-soft px-1.5 py-0.5 text-[10px] text-brand hover:underline cursor-pointer"
                >
                  批准发放
                </button>
              )}
            </div>
          ) : (
            <span className="text-xs text-muted">—</span>
          ),
      },
      {
        accessorKey: 'status',
        header: '状态',
        cell: ({ row }) => (
          <span
            className={cn(
              'inline-flex rounded px-2 py-0.5 text-xs font-medium',
              row.original.status === 3
                ? 'bg-success/15 text-success'
                : row.original.status === 0
                  ? 'bg-warning/15 text-warning'
                  : 'bg-subtle text-secondary',
            )}
          >
            {ORDER_STATUS_LABELS[row.original.status] ?? row.original.status}
          </span>
        ),
      },
      {
        accessorKey: 'created_at',
        header: '创建时间',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">{formatDateTime(row.original.created_at)}</span>
        ),
      },
      {
        id: 'actions',
        header: '操作',
        cell: ({ row }) => (
          <div className="inline-flex items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => setDetailId(row.original.id)}
              title="查看详情"
            >
              <Eye className="h-3.5 w-3.5" />
            </Button>
            {row.original.status === 0 && (
              <>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  onClick={() => markPaidMutation.mutate(row.original.trade_no)}
                  title="手动确认已支付"
                >
                  <CheckCircle2 className="h-3.5 w-3.5 text-success" />
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  onClick={() => cancelMutation.mutate(row.original.trade_no)}
                  title="取消订单"
                >
                  <XCircle className="h-3.5 w-3.5 text-danger" />
                </Button>
              </>
            )}
          </div>
        ),
      },
    ],
    [cancelMutation, markPaidMutation, updateCommissionMutation],
  );

  return (
    <div className="space-y-5">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-semibold text-foreground">订单与账务流水</h1>
          <p className="text-xs text-secondary">
            支持订单检索、人工补单确认开通、旧单折抵明细审查与邀请佣金核准。
          </p>
        </div>

        <Button type="button" onClick={() => setAssignOpen(true)}>
          <Plus className="h-4 w-4" />
          <span>手动派发订单</span>
        </Button>
      </div>

      {/* Filters */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative w-64">
            <Search className="pointer-events-none absolute top-1/2 left-3 h-4 w-4 -translate-y-1/2 text-muted" />
            <Input
              placeholder="搜索订单号 trade_no..."
              value={tradeNoSearch}
              onChange={(e) => {
                setTradeNoSearch(e.target.value);
                setPage(1);
              }}
              className="pl-9 font-mono text-xs"
            />
          </div>

          <Select
            className="w-36"
            value={statusFilter}
            onChange={(e) => {
              setStatusFilter(e.target.value);
              setPage(1);
            }}
          >
            <option value="ALL">全部状态</option>
            <option value="0">待支付</option>
            <option value="1">开通中</option>
            <option value="3">已完成</option>
            <option value="2">已取消</option>
          </Select>
        </div>

        <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
          <Switch
            checked={commissionOnly}
            onCheckedChange={(v) => {
              setCommissionOnly(v);
              setPage(1);
            }}
          />
          <span>仅显示含返佣订单</span>
        </label>
      </div>

      <DataTable
        columns={columns}
        data={ordersQuery.data?.data ?? []}
        isLoading={ordersQuery.isLoading}
        pagination={{
          page,
          pageSize: 15,
          total: ordersQuery.data?.total ?? 0,
          onPageChange: setPage,
        }}
      />

      {/* Order Detail Drawer */}
      <Dialog
        open={detailId !== null}
        onOpenChange={(open) => {
          if (!open) setDetailId(null);
        }}
      >
        <DrawerContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>订单账务详情</DialogTitle>
            <DialogDescription className="font-mono">
              {detailQuery.data?.trade_no ?? ''}
            </DialogDescription>
          </DialogHeader>

          {detailQuery.isLoading || !detailQuery.data ? (
            <p className="py-6 text-sm text-secondary">正在加载详情...</p>
          ) : (
            <div className="mt-5 space-y-4 text-sm tabular-nums">
              <div className="grid grid-cols-2 gap-3 rounded-xl border border-border bg-subtle/30 p-4">
                <div>
                  <span className="text-xs text-secondary">应付总额</span>
                  <p className="mt-0.5 text-lg font-semibold text-foreground">
                    {formatCents(detailQuery.data.total_amount)}
                  </p>
                </div>
                <div>
                  <span className="text-xs text-secondary">订单状态</span>
                  <p className="mt-0.5 font-medium text-foreground">
                    {ORDER_STATUS_LABELS[detailQuery.data.status]}
                  </p>
                </div>
                <div>
                  <span className="text-xs text-secondary">优惠抵扣</span>
                  <p className="mt-0.5 text-foreground">
                    {formatCents(detailQuery.data.discount_amount)}
                  </p>
                </div>
                <div>
                  <span className="text-xs text-secondary">余额支付抵扣</span>
                  <p className="mt-0.5 text-foreground">
                    {formatCents(detailQuery.data.balance_amount)}
                  </p>
                </div>
                <div>
                  <span className="text-xs text-secondary">旧单剩余折抵</span>
                  <p className="mt-0.5 text-foreground">
                    {formatCents(detailQuery.data.surplus_amount)}
                  </p>
                </div>
                <div>
                  <span className="text-xs text-secondary">网关流水号</span>
                  <p className="mt-0.5 font-mono text-xs text-foreground">
                    {detailQuery.data.callback_no ?? '—'}
                  </p>
                </div>
              </div>
            </div>
          )}
        </DrawerContent>
      </Dialog>

      {/* Manual Assign Order Modal */}
      <Dialog open={assignOpen} onOpenChange={setAssignOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>手动为用户派发订单</DialogTitle>
            <DialogDescription>创建待支付订单后可在列表中一键确认收款开通。</DialogDescription>
          </DialogHeader>

          <form onSubmit={handleAssignSubmit} className="space-y-4">
            <div className="space-y-1.5">
              <Label>目标用户邮箱</Label>
              <Input
                type="email"
                required
                placeholder="user@example.com"
                value={assignEmail}
                onChange={(e) => setAssignEmail(e.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <Label>指定套餐</Label>
              <Select
                required
                value={assignPlanId}
                onChange={(e) => setAssignPlanId(e.target.value)}
              >
                <option value="">请选择套餐</option>
                {(plansQuery.data ?? []).map((p) => (
                  <option key={p.id} value={String(p.id)}>
                    {p.name}
                  </option>
                ))}
              </Select>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>付款周期</Label>
                <Select value={assignPeriod} onChange={(e) => setAssignPeriod(e.target.value)}>
                  {PLAN_PERIOD_KEYS.map((k) => (
                    <option key={k} value={k}>
                      {PLAN_PERIOD_LABELS[k]}
                    </option>
                  ))}
                </Select>
              </div>

              <div className="space-y-1.5">
                <Label>自定义订单金额 (元)</Label>
                <Input
                  inputMode="decimal"
                  value={assignTotalYuan}
                  onChange={(e) => setAssignTotalYuan(e.target.value)}
                />
              </div>
            </div>

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setAssignOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={assignMutation.isPending}>
                创建订单
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}
