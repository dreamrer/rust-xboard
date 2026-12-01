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
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { formatDateTime } from '@/lib/format';
import { useToast } from '@/providers/toast';

const groupSchema = z.object({
  name: z.string().trim().min(1, '请输入权限组名称'),
});

type GroupFormValues = z.infer<typeof groupSchema>;

export function NodeGroupsPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editing, setEditing] = useState<Schemas['ServerGroupDto'] | null>(null);

  const form = useForm<GroupFormValues>({
    resolver: zodResolver(groupSchema),
    defaultValues: { name: '' },
  });

  const groupsQuery = useQuery({
    queryKey: ['admin', 'server-groups'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/group/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const saveMutation = useMutation({
    mutationFn: async (values: GroupFormValues) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/group/save', {
          params: { path: adminPathParams() },
          body: {
            id: editing?.id ?? null,
            name: values.name,
          },
        }),
      ),
    onSuccess: () => {
      setDialogOpen(false);
      void queryClient.invalidateQueries({ queryKey: ['admin', 'server-groups'] });
      toast.success('权限组已保存');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '保存失败');
    },
  });

  const dropMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/group/drop', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'server-groups'] });
      toast.success('权限组已删除');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '删除失败');
    },
  });

  const openModal = (group: Schemas['ServerGroupDto'] | null) => {
    setEditing(group);
    form.reset({ name: group?.name ?? '' });
    setDialogOpen(true);
  };

  const columns = useMemo<ColumnDef<Schemas['ServerGroupDto']>[]>(
    () => [
      {
        accessorKey: 'id',
        header: 'ID',
        cell: ({ row }) => <span className="font-mono text-xs">#{row.original.id}</span>,
      },
      {
        accessorKey: 'name',
        header: '权限组名称',
        cell: ({ row }) => <span className="font-medium">{row.original.name}</span>,
      },
      {
        accessorKey: 'users_count',
        header: '关联用户数',
      },
      {
        accessorKey: 'server_count',
        header: '关联节点数',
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
          <h1 className="text-xl font-semibold text-foreground">权限组管理</h1>
          <p className="text-xs text-secondary">
            将套餐与代理节点通过权限组解耦绑定，灵活控制不同等级用户的可见线路。
          </p>
        </div>

        <Button type="button" onClick={() => openModal(null)}>
          <Plus className="h-4 w-4" />
          <span>新建权限组</span>
        </Button>
      </div>

      <DataTable
        columns={columns}
        data={groupsQuery.data ?? []}
        isLoading={groupsQuery.isLoading}
      />

      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>{editing ? '编辑权限组' : '新建权限组'}</DialogTitle>
            <DialogDescription>权限组名称将用于后台节点与套餐关联选择。</DialogDescription>
          </DialogHeader>

          <form
            onSubmit={form.handleSubmit((vals) => saveMutation.mutate(vals))}
            className="space-y-4"
          >
            <div className="space-y-1.5">
              <Label>权限组名称</Label>
              <Input placeholder="标准专线组 / 旗舰 IEPL 组" {...form.register('name')} />
              {form.formState.errors.name && (
                <p className="text-xs text-danger">{form.formState.errors.name.message}</p>
              )}
            </div>

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setDialogOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saveMutation.isPending}>
                保存
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}
