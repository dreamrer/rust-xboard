import { zodResolver } from '@hookform/resolvers/zod';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ColumnDef } from '@tanstack/react-table';
import { Edit3, Plus, Trash2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useForm } from 'react-hook-form';
import { z } from 'zod';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { DataTable } from '@/components/ui/data-table';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input, Select, Textarea } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { formatDateTime } from '@/lib/format';
import { useToast } from '@/providers/toast';

const routeSchema = z.object({
  remarks: z.string().trim().min(1, '请输入规则备注'),
  matchesText: z.string().trim().min(1, '请至少输入一条匹配规则'),
  action: z.enum(['block', 'dns', 'direct', 'proxy']),
  actionValue: z.string().trim(),
});

type RouteFormValues = z.infer<typeof routeSchema>;

export function NodeRoutesPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editing, setEditing] = useState<Schemas['ServerRouteDto'] | null>(null);

  const form = useForm<RouteFormValues>({
    resolver: zodResolver(routeSchema),
    defaultValues: {
      remarks: '',
      matchesText: '',
      action: 'block',
      actionValue: '',
    },
  });

  const routesQuery = useQuery({
    queryKey: ['admin', 'server-routes'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/route/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const saveMutation = useMutation({
    mutationFn: async (values: RouteFormValues) => {
      const matches = values.matchesText
        .split('\n')
        .map((l) => l.trim())
        .filter(Boolean);
      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/route/save', {
          params: { path: adminPathParams() },
          body: {
            id: editing?.id ?? null,
            remarks: values.remarks,
            match: matches,
            action: values.action,
            action_value: values.actionValue || null,
          },
        }),
      );
    },
    onSuccess: () => {
      setDialogOpen(false);
      void queryClient.invalidateQueries({ queryKey: ['admin', 'server-routes'] });
      toast.success('路由规则已保存');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '保存失败');
    },
  });

  const dropMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/route/drop', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'server-routes'] });
      toast.success('路由规则已删除');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '删除失败');
    },
  });

  const openModal = (item: Schemas['ServerRouteDto'] | null) => {
    setEditing(item);
    form.reset({
      remarks: item?.remarks ?? '',
      matchesText: item?.match.join('\n') ?? '',
      action:
        item?.action === 'dns' || item?.action === 'direct' || item?.action === 'proxy'
          ? item.action
          : 'block',
      actionValue: item?.action_value ?? '',
    });
    setDialogOpen(true);
  };

  const columns = useMemo<ColumnDef<Schemas['ServerRouteDto']>[]>(
    () => [
      {
        accessorKey: 'id',
        header: 'ID',
        cell: ({ row }) => <span className="font-mono text-xs">#{row.original.id}</span>,
      },
      {
        accessorKey: 'remarks',
        header: '规则名称',
        cell: ({ row }) => <span className="font-medium">{row.original.remarks}</span>,
      },
      {
        id: 'match_count',
        header: '匹配条目数',
        cell: ({ row }) => <span>{row.original.match.length} 条</span>,
      },
      {
        accessorKey: 'action',
        header: '执行动作',
        cell: ({ row }) => (
          <span className="rounded bg-brand-soft px-2 py-0.5 text-xs font-medium text-brand">
            {row.original.action.toUpperCase()}
            {row.original.action_value ? ` (${row.original.action_value})` : ''}
          </span>
        ),
      },
      {
        accessorKey: 'updated_at',
        header: '更新时间',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">{formatDateTime(row.original.updated_at)}</span>
        ),
      },
      {
        id: 'actions',
        header: '操作',
        enableSorting: false,
        cell: ({ row }) => (
          <div className="inline-flex items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => openModal(row.original)}
            >
              <Edit3 className="h-3.5 w-3.5" />
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => dropMutation.mutate(row.original.id)}
            >
              <Trash2 className="h-3.5 w-3.5 text-danger" />
            </Button>
          </div>
        ),
      },
    ],
    [dropMutation],
  );

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold text-foreground">节点路由规则</h1>
          <p className="text-xs text-secondary">
            配置服务端审计屏蔽（BT / 垃圾邮件）或自定义 DNS 分流规则，通过 UniProxy config 自动下发。
          </p>
        </div>

        <Button type="button" onClick={() => openModal(null)}>
          <Plus className="h-4 w-4" />
          <span>新建路由规则</span>
        </Button>
      </div>

      <DataTable
        columns={columns}
        data={routesQuery.data ?? []}
        isLoading={routesQuery.isLoading}
      />

      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>{editing ? '编辑路由规则' : '新建路由规则'}</DialogTitle>
            <DialogDescription>每行填写一条域名、CIDR 或协议匹配表达式。</DialogDescription>
          </DialogHeader>

          <form
            onSubmit={form.handleSubmit((vals) => saveMutation.mutate(vals))}
            className="space-y-4"
          >
            <div className="space-y-1.5">
              <Label>规则备注</Label>
              <Input placeholder="屏蔽常见 BT 与挖矿域名" {...form.register('remarks')} />
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>执行动作</Label>
                <Select {...form.register('action')}>
                  <option value="block">阻断连接 (block)</option>
                  <option value="dns">指定 DNS 解析 (dns)</option>
                  <option value="direct">服务端直连 (direct)</option>
                  <option value="proxy">指定出站代理 (proxy)</option>
                </Select>
              </div>

              <div className="space-y-1.5">
                <Label>动作附加值 (如 DNS IP 或出站 Tag)</Label>
                <Input placeholder="1.1.1.1" {...form.register('actionValue')} />
              </div>
            </div>

            <div className="space-y-1.5">
              <Label>匹配规则列表 (每行一条)</Label>
              <Textarea
                rows={6}
                placeholder={'protocol:bittorrent\nregexp:.*\\.torrent$'}
                className="font-mono text-xs"
                {...form.register('matchesText')}
              />
            </div>

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setDialogOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saveMutation.isPending}>
                保存规则
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}
