import { useQuery } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import { adminPathParams, apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/controls';
import { type ColumnDef, DataTable } from '@/components/ui/data-table';
import { SearchField } from '@/components/ui/input';
import { formatBytes, formatDateTime } from '@/lib/format';
import { Glass } from "glisse";


export function SystemPage() {
  const [auditPage, setAuditPage] = useState(1);
  const [auditKeyword, setAuditKeyword] = useState('');
  const [resetPage, setResetPage] = useState(1);

  const statusQuery = useQuery({
    queryKey: ['admin', 'system-status'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/system/getSystemStatus', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const redisCacheQuery = useQuery({
    queryKey: ['admin', 'redis-cache'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/system/redisCache', {
          params: { path: adminPathParams() },
        }),
      ),
    refetchInterval: 15_000,
  });

  const queueQuery = useQuery({
    queryKey: ['admin', 'queue-stats'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/system/getQueueStats', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const auditQuery = useQuery({
    queryKey: ['admin', 'audit-logs', auditPage, auditKeyword.trim()],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/system/getAuditLog', {
          params: {
            path: adminPathParams(),
            query: {
              current: auditPage,
              page_size: 15,
              keyword: auditKeyword.trim() || undefined,
            },
          },
        }),
      ),
  });

  const resetLogsQuery = useQuery({
    queryKey: ['admin', 'traffic-reset-logs', resetPage],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/traffic-reset/logs', {
          params: {
            path: adminPathParams(),
            query: { page: resetPage, per_page: 15 },
          },
        }),
      ),
  });

  const auditColumns = useMemo<ColumnDef<Schemas['AuditLogItemDto']>[]>(
    () => [
      {
        accessorKey: 'id',
        header: 'ID',
        cell: ({ row }) => <span className="font-mono text-xs">#{row.original.id}</span>,
      },
      {
        id: 'admin',
        header: '操作管理员',
        cell: ({ row }) => (
          <span className="text-xs font-medium">
            {row.original.admin?.email ?? `#${row.original.admin_id}`}
          </span>
        ),
      },
      {
        accessorKey: 'action',
        header: '审计动作',
        cell: ({ row }) => (
          <span className="rounded bg-brand-soft px-2 py-0.5 font-mono text-xs text-brand">
            {row.original.action}
          </span>
        ),
      },
      {
        accessorKey: 'uri',
        header: '请求路径',
        cell: ({ row }) => (
          <span className="font-mono text-xs text-secondary">{row.original.uri}</span>
        ),
      },
      {
        accessorKey: 'ip',
        header: '来源 IP',
        cell: ({ row }) => (
          <span className="font-mono text-xs text-secondary">{row.original.ip ?? '—'}</span>
        ),
      },
      {
        accessorKey: 'created_at',
        header: '操作时间',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">{formatDateTime(row.original.created_at)}</span>
        ),
      },
    ],
    [],
  );

  const resetColumns = useMemo<ColumnDef<Schemas['TrafficResetLogItemDto']>[]>(
    () => [
      {
        accessorKey: 'id',
        header: 'ID',
        cell: ({ row }) => <span className="font-mono text-xs">#{row.original.id}</span>,
      },
      {
        accessorKey: 'user_email',
        header: '用户',
        cell: ({ row }) => (
          <span className="text-xs font-medium">
            {row.original.user_email ?? `#${row.original.user_id}`}
          </span>
        ),
      },
      {
        accessorKey: 'reset_type_name',
        header: '重置策略',
      },
      {
        accessorKey: 'trigger_source_name',
        header: '触发来源',
      },
      {
        id: 'old_traffic',
        header: '清零前已用流量',
        enableSorting: false,
        cell: ({ row }) => (
          <span className="text-xs font-medium text-foreground">
            {row.original.old_traffic?.formatted || formatBytes(row.original.old_traffic?.total)}
          </span>
        ),
      },
      {
        accessorKey: 'reset_time',
        header: '执行时间',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">{formatDateTime(row.original.reset_time)}</span>
        ),
      },
    ],
    [],
  );

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-semibold text-foreground">系统监控与安全审计日志</h1>
        <p className="text-xs text-secondary">
          实时监控 Tokio 定时任务调度器、异步任务吞吐以及脱敏后的管理员写操作审计轨迹。
        </p>
      </div>

      {/* Runtime Cards */}
      <div className="grid grid-cols-2 gap-4 sm:grid-cols-5">
        <Glass variant="regular" className="rounded-xl p-4">
          <span className="text-xs text-secondary">Cron 调度器状态</span>
          <p className="mt-1 text-lg font-semibold text-foreground">
            {statusQuery.data?.schedule ? '正常运行' : '未就绪'}
          </p>
        </Glass>
        <Glass variant="regular" className="rounded-xl p-4">
          <span className="text-xs text-secondary">异步队列消费者</span>
          <p className="mt-1 text-lg font-semibold text-foreground">
            {queueQuery.data?.status ? '在线运行' : '待机'}
          </p>
        </Glass>
        <Glass variant="regular" className="rounded-xl p-4">
          <span className="text-xs text-secondary">Redis 缓存状态</span>
          <p
            className={
              redisCacheQuery.data?.state === 'active'
                ? 'mt-1 text-lg font-semibold text-emerald-600 dark:text-emerald-400'
                : redisCacheQuery.data?.state === 'fallback'
                  ? 'mt-1 text-lg font-semibold text-amber-600 dark:text-amber-400'
                  : 'mt-1 text-lg font-semibold text-foreground'
            }
          >
            {redisCacheQuery.data?.state === 'active'
              ? '已启用'
              : redisCacheQuery.data?.state === 'fallback'
                ? '已回退 PG'
                : '未启用（仅 PG）'}
          </p>
        </Glass>
        <Glass variant="regular" className="rounded-xl p-4 tabular-nums">
          <span className="text-xs text-secondary">近期已处理任务</span>
          <p className="mt-1 text-lg font-semibold text-foreground">
            {queueQuery.data?.recentJobs ?? 0}
          </p>
        </Glass>
        <Glass variant="regular" className="rounded-xl p-4 tabular-nums">
          <span className="text-xs text-secondary">异常失败任务</span>
          <p className="mt-1 text-lg font-semibold text-danger">
            {queueQuery.data?.failedJobs ?? 0}
          </p>
        </Glass>
      </div>

      <Tabs defaultValue="audit" className="space-y-4">
        <TabsList>
          <TabsTrigger value="audit">管理员操作审计日志</TabsTrigger>
          <TabsTrigger value="traffic-reset">用户流量重置流水</TabsTrigger>
        </TabsList>

        <TabsContent value="audit" className="space-y-4">
          <search className="w-full max-w-72">
            <SearchField
              aria-label="搜索审计日志"
              name="audit_keyword"
              enterKeyHint="search"
              placeholder="搜索审计动作或请求路径..."
              value={auditKeyword}
              onValueChange={(next) => {
                setAuditKeyword(next);
                setAuditPage(1);
              }}
            />
          </search>

          <DataTable
            columns={auditColumns}
            data={auditQuery.data?.data ?? []}
            isLoading={auditQuery.isLoading}
            pagination={{
              page: auditPage,
              pageSize: 15,
              total: auditQuery.data?.total ?? 0,
              onPageChange: setAuditPage,
            }}
          />
        </TabsContent>

        <TabsContent value="traffic-reset">
          <DataTable
            columns={resetColumns}
            data={resetLogsQuery.data?.data ?? []}
            isLoading={resetLogsQuery.isLoading}
            pagination={{
              page: resetPage,
              pageSize: 15,
              total: resetLogsQuery.data?.pagination.total ?? 0,
              onPageChange: setResetPage,
            }}
          />
        </TabsContent>
      </Tabs>
    </div>
  );
}
