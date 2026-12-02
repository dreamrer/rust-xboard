import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import {
  Activity,
  ArrowDownRight,
  ArrowUpRight,
  Coins,
  MessageSquare,
  RefreshCw,
  Server,
  TrendingUp,
  Users,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  CartesianGrid,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts';
import { adminPathParams, apiClient, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { bytesToGiBNumber, formatBytes, formatCents } from '@/lib/format';
import { cn } from '@/lib/utils';

interface DailyChartPoint {
  date: string;
  paidYuan: number;
  commissionYuan: number;
  paidCount: number;
}

function parseDailyOrderPoints(rawList: unknown[]): DailyChartPoint[] {
  const out: DailyChartPoint[] = [];
  for (const item of rawList) {
    if (typeof item !== 'object' || item === null) continue;
    const rec = item as Record<string, unknown>;
    const date = typeof rec.date === 'string' ? rec.date : '';
    if (!date) continue;
    const paidCents = typeof rec.paid_total === 'number' ? rec.paid_total : 0;
    const commCents = typeof rec.commission_total === 'number' ? rec.commission_total : 0;
    const paidCount = typeof rec.paid_count === 'number' ? rec.paid_count : 0;
    out.push({
      date: date.slice(5),
      paidYuan: Math.round(paidCents) / 100,
      commissionYuan: Math.round(commCents) / 100,
      paidCount,
    });
  }
  return out;
}

function GrowthBadge({ value }: { value: number }) {
  const positive = value >= 0;
  return (
    <span
      className={cn(
        'inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-xs font-semibold tabular-nums',
        positive ? 'bg-success/12 text-success' : 'bg-danger/12 text-danger',
      )}
    >
      {positive ? (
        <ArrowUpRight className="h-3.5 w-3.5" />
      ) : (
        <ArrowDownRight className="h-3.5 w-3.5" />
      )}
      <span>
        {positive ? '+' : ''}
        {value.toFixed(1)}%
      </span>
    </span>
  );
}

export function DashboardPage() {
  const [rankDay, setRankDay] = useState<'today' | 'yesterday'>('today');

  const statsQuery = useQuery({
    queryKey: ['admin', 'stat', 'dashboard'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/stat/getStats', {
          params: { path: adminPathParams() },
        }),
      ),
    refetchInterval: 30_000,
  });

  const orderTrendQuery = useQuery({
    queryKey: ['admin', 'stat', 'order-trend'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/stat/getOrder', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const todayRankQuery = useQuery({
    queryKey: ['admin', 'stat', 'rank-today'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/stat/getServerLastRank', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const yesterdayRankQuery = useQuery({
    queryKey: ['admin', 'stat', 'rank-yesterday'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/stat/getServerYesterdayRank', {
          params: { path: adminPathParams() },
        }),
      ),
    enabled: rankDay === 'yesterday',
  });

  const systemStatusQuery = useQuery({
    queryKey: ['admin', 'system', 'status'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/system/getSystemStatus', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const s = statsQuery.data;
  const orderChartData = useMemo(
    () => parseDailyOrderPoints(orderTrendQuery.data?.list ?? []),
    [orderTrendQuery.data?.list],
  );

  const activeRanks = rankDay === 'today' ? todayRankQuery.data ?? [] : yesterdayRankQuery.data ?? [];
  const nodeRankChartData = useMemo(
    () =>
      activeRanks.slice(0, 10).map((item) => ({
        name: item.server_name,
        protocol: item.server_type.toUpperCase(),
        uploadGB: bytesToGiBNumber(item.u),
        downloadGB: bytesToGiBNumber(item.d),
        totalGB: bytesToGiBNumber(item.total),
        rawTotal: item.total,
      })),
    [activeRanks],
  );

  const handleRefreshAll = () => {
    void statsQuery.refetch();
    void orderTrendQuery.refetch();
    void todayRankQuery.refetch();
    if (rankDay === 'yesterday') void yesterdayRankQuery.refetch();
  };

  return (
    <div className="space-y-6">
      {/* Header */}
      <div className="flex flex-col gap-3 sm:flex-row sm:items-end sm:justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight text-foreground">运营与财务概览</h1>
          <p className="mt-1 text-sm text-secondary">
            实时聚合订单实收金额、用户增长、在线节点心跳与线路流量消耗排行。
          </p>
        </div>

        <div className="flex items-center gap-2.5">
          {systemStatusQuery.data && (
            <span className="inline-flex items-center gap-2 rounded-xl border border-border bg-surface px-3.5 py-1.5 text-xs font-medium text-secondary shadow-2xs">
              <span
                className={cn(
                  'h-2 w-2 rounded-full',
                  systemStatusQuery.data.schedule ? 'bg-success' : 'bg-warning',
                )}
              />
              <span>调度器: {systemStatusQuery.data.schedule ? '运行中' : '待机'}</span>
            </span>
          )}
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={statsQuery.isFetching}
            onClick={handleRefreshAll}
          >
            <RefreshCw className={cn('h-3.5 w-3.5', statsQuery.isFetching && 'animate-spin')} />
            <span>刷新数据</span>
          </Button>
        </div>
      </div>

      {/* Primary KPI Grid */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <div className="xb-surface rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-secondary">
            <span>今日实收金额</span>
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand-soft text-brand">
              <Coins className="h-4 w-4" />
            </div>
          </div>
          <div className="mt-3 flex items-baseline justify-between gap-2">
            <span className="font-[var(--font-display)] text-2xl font-bold text-foreground tabular-nums">
              {formatCents(s?.todayIncome)}
            </span>
            {s && <GrowthBadge value={s.dayIncomeGrowth} />}
          </div>
          <p className="mt-2.5 text-xs text-muted tabular-nums">
            今日消耗流量: {formatBytes(s?.todayTraffic.total)}
          </p>
        </div>

        <div className="xb-surface rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-secondary">
            <span>本月累计收入</span>
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-success/12 text-success">
              <TrendingUp className="h-4 w-4" />
            </div>
          </div>
          <div className="mt-3 flex items-baseline justify-between gap-2">
            <span className="font-[var(--font-display)] text-2xl font-bold text-foreground tabular-nums">
              {formatCents(s?.currentMonthIncome)}
            </span>
            {s && <GrowthBadge value={s.monthIncomeGrowth} />}
          </div>
          <p className="mt-2.5 text-xs text-muted tabular-nums">
            上月实收: {formatCents(s?.lastMonthIncome)} · 待审佣金:{' '}
            {formatCents(s?.commissionPendingTotal)}
          </p>
        </div>

        <div className="xb-surface rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-secondary">
            <span>本月新增用户</span>
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand-soft text-brand">
              <Users className="h-4 w-4" />
            </div>
          </div>
          <div className="mt-3 flex items-baseline justify-between gap-2">
            <span className="font-[var(--font-display)] text-2xl font-bold text-foreground tabular-nums">
              {s?.currentMonthNewUsers ?? 0}
            </span>
            {s && <GrowthBadge value={s.userGrowth} />}
          </div>
          <p className="mt-2.5 text-xs text-muted tabular-nums">
            总用户: {s?.totalUsers ?? 0} · 有效订阅: {s?.activeUsers ?? 0}
          </p>
        </div>

        <div className="xb-surface rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-secondary">
            <span>实时在线与待办</span>
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand-soft text-brand">
              <Activity className="h-4 w-4" />
            </div>
          </div>
          <div className="mt-3 flex items-baseline justify-between gap-2 tabular-nums">
            <span className="font-[var(--font-display)] text-2xl font-bold text-foreground">
              {s?.onlineUsers ?? 0}{' '}
              <span className="font-sans text-xs font-normal text-secondary">在线用户</span>
            </span>
            <span className="text-xs font-medium text-secondary">{s?.onlineNodes ?? 0} 在线节点</span>
          </div>
          <div className="mt-2.5 flex items-center justify-between text-xs text-muted tabular-nums">
            <span>在线设备: {s?.onlineDevices ?? 0}</span>
            <Link to="/tickets" className="inline-flex items-center gap-1 font-medium text-brand hover:underline">
              <MessageSquare className="h-3 w-3" />
              <span>待办工单: {s?.ticketPendingTotal ?? 0}</span>
            </Link>
          </div>
        </div>
      </div>

      {/* Charts Row: Revenue Trend + Node Traffic Ranking */}
      <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
        {/* Daily Revenue & Commission Trend */}
        <section className="xb-surface min-w-0 overflow-hidden rounded-2xl p-6 lg:col-span-7">
          <div className="mb-5 flex flex-wrap items-center justify-between gap-2">
            <div>
              <h2 className="text-base font-bold text-foreground">近期收入与返佣趋势</h2>
              <p className="mt-0.5 text-xs text-secondary tabular-nums">
                区间总实收 {formatCents(orderTrendQuery.data?.summary.paid_total)}（
                {orderTrendQuery.data?.summary.paid_count ?? 0} 笔）· 佣金支出{' '}
                {formatCents(orderTrendQuery.data?.summary.commission_total)}
              </p>
            </div>
          </div>

          {orderChartData.length === 0 ? (
            <div className="flex h-72 items-center justify-center text-sm text-secondary">
              暂无历史日结统计数据
            </div>
          ) : (
            <div className="h-72 w-full min-w-0">
              <ResponsiveContainer width="100%" height="100%" minWidth={0}>
                <AreaChart data={orderChartData} margin={{ top: 8, right: 12, left: 0, bottom: 0 }}>
                  <defs>
                    <linearGradient id="paidFill" x1="0" y1="0" x2="0" y2="1">
                      <stop offset="5%" stopColor="var(--brand)" stopOpacity={0.28} />
                      <stop offset="95%" stopColor="var(--brand)" stopOpacity={0} />
                    </linearGradient>
                    <linearGradient id="commFill" x1="0" y1="0" x2="0" y2="1">
                      <stop offset="5%" stopColor="var(--success)" stopOpacity={0.18} />
                      <stop offset="95%" stopColor="var(--success)" stopOpacity={0} />
                    </linearGradient>
                  </defs>
                  <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" vertical={false} />
                  <XAxis dataKey="date" tick={{ fontSize: 11, fill: 'var(--secondary)' }} axisLine={false} tickLine={false} />
                  <YAxis tick={{ fontSize: 11, fill: 'var(--secondary)' }} axisLine={false} tickLine={false} />
                  <Tooltip
                    contentStyle={{
                      backgroundColor: 'var(--surface)',
                      borderColor: 'var(--border)',
                      borderRadius: '0.75rem',
                      boxShadow: 'var(--shadow-elevated)',
                      fontSize: '12px',
                    }}
                  />
                  <Area
                    type="monotone"
                    dataKey="paidYuan"
                    name="实收金额 (元)"
                    stroke="var(--brand)"
                    strokeWidth={2.2}
                    fill="url(#paidFill)"
                  />
                  <Area
                    type="monotone"
                    dataKey="commissionYuan"
                    name="佣金支出 (元)"
                    stroke="var(--success)"
                    strokeWidth={1.8}
                    fill="url(#commFill)"
                  />
                </AreaChart>
              </ResponsiveContainer>
            </div>
          )}
        </section>

        {/* Node Traffic Ranking Bar Chart */}
        <section className="xb-surface min-w-0 overflow-hidden rounded-2xl p-6 lg:col-span-5">
          <div className="mb-5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Server className="h-4 w-4 text-brand" />
              <h2 className="text-base font-bold text-foreground">节点流量排行 (GB)</h2>
            </div>

            <div className="inline-flex rounded-xl border border-border/80 bg-subtle/85 p-1 text-xs">
              <button
                type="button"
                onClick={() => setRankDay('today')}
                className={cn(
                  'rounded-lg px-2.5 py-1 font-medium transition-[background-color,color,box-shadow] duration-150 cursor-pointer',
                  rankDay === 'today' ? 'bg-surface text-foreground shadow-xs' : 'text-secondary hover:text-foreground',
                )}
              >
                今日
              </button>
              <button
                type="button"
                onClick={() => setRankDay('yesterday')}
                className={cn(
                  'rounded-lg px-2.5 py-1 font-medium transition-[background-color,color,box-shadow] duration-150 cursor-pointer',
                  rankDay === 'yesterday'
                    ? 'bg-surface text-foreground shadow-xs'
                    : 'text-secondary hover:text-foreground',
                )}
              >
                昨日
              </button>
            </div>
          </div>

          {nodeRankChartData.length === 0 ? (
            <div className="flex h-72 items-center justify-center text-sm text-secondary">
              暂无节点流量统计排行
            </div>
          ) : (
            <div className="h-72 w-full min-w-0">
              <ResponsiveContainer width="100%" height="100%" minWidth={0}>
                <BarChart
                  data={nodeRankChartData}
                  layout="vertical"
                  margin={{ top: 4, right: 16, left: 8, bottom: 4 }}
                >
                  <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" horizontal={false} />
                  <XAxis type="number" tick={{ fontSize: 11, fill: 'var(--secondary)' }} axisLine={false} tickLine={false} />
                  <YAxis
                    type="category"
                    dataKey="name"
                    width={108}
                    tick={{ fontSize: 11, fill: 'var(--fg)' }}
                    axisLine={false}
                    tickLine={false}
                  />
                  <Tooltip
                    contentStyle={{
                      backgroundColor: 'var(--surface)',
                      borderColor: 'var(--border)',
                      borderRadius: '0.75rem',
                      boxShadow: 'var(--shadow-elevated)',
                      fontSize: '12px',
                    }}
                  />
                  <Bar
                    dataKey="downloadGB"
                    name="下行 (GB)"
                    stackId="traffic"
                    fill="var(--brand)"
                    radius={[0, 0, 0, 0]}
                  />
                  <Bar
                    dataKey="uploadGB"
                    name="上行 (GB)"
                    stackId="traffic"
                    fill="#93c5fd"
                    radius={[0, 5, 5, 0]}
                  />
                </BarChart>
              </ResponsiveContainer>
            </div>
          )}
        </section>
      </div>

      {/* Traffic Totals Footer Strip */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
        <div className="xb-surface rounded-2xl p-5 tabular-nums">
          <span className="text-xs font-medium text-secondary">今日全站流量 (↑ / ↓)</span>
          <p className="mt-1.5 font-[var(--font-display)] text-lg font-bold text-foreground">
            {formatBytes(s?.todayTraffic.total)}
          </p>
          <p className="mt-1 text-xs text-muted">
            ↑ {formatBytes(s?.todayTraffic.upload)} · ↓ {formatBytes(s?.todayTraffic.download)}
          </p>
        </div>

        <div className="xb-surface rounded-2xl p-5 tabular-nums">
          <span className="text-xs font-medium text-secondary">本月全站流量 (↑ / ↓)</span>
          <p className="mt-1.5 font-[var(--font-display)] text-lg font-bold text-foreground">
            {formatBytes(s?.monthTraffic.total)}
          </p>
          <p className="mt-1 text-xs text-muted">
            ↑ {formatBytes(s?.monthTraffic.upload)} · ↓ {formatBytes(s?.monthTraffic.download)}
          </p>
        </div>

        <div className="xb-surface rounded-2xl p-5 tabular-nums">
          <span className="text-xs font-medium text-secondary">历史累计总流量</span>
          <p className="mt-1.5 font-[var(--font-display)] text-lg font-bold text-foreground">
            {formatBytes(s?.totalTraffic.total)}
          </p>
          <p className="mt-1 text-xs text-muted">
            本月已结佣金: {formatCents(s?.currentMonthCommissionPayout)}
          </p>
        </div>
      </div>
    </div>
  );
}
