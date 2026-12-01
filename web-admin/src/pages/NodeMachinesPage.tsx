import { zodResolver } from '@hookform/resolvers/zod';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ColumnDef } from '@tanstack/react-table';
import { Activity, Copy, Edit3, KeyRound, Plus, Terminal, Trash2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useForm } from 'react-hook-form';
import {
  CartesianGrid,
  Line,
  LineChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts';
import { z } from 'zod';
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
} from '@/components/ui/dialog';
import { Input, Textarea } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { formatDateTime } from '@/lib/format';
import { useToast } from '@/providers/toast';

const machineSchema = z.object({
  name: z.string().trim().min(1, '请输入机器名称'),
  notes: z.string(),
  isActive: z.boolean(),
});

type MachineFormValues = z.infer<typeof machineSchema>;

export function NodeMachinesPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [editOpen, setEditOpen] = useState(false);
  const [editing, setEditing] = useState<Schemas['ServerMachineDto'] | null>(null);
  const [installModal, setInstallModal] = useState<{
    machineId: number;
    name: string;
  } | null>(null);
  const [historyModal, setHistoryModal] = useState<Schemas['ServerMachineDto'] | null>(null);

  const form = useForm<MachineFormValues>({
    resolver: zodResolver(machineSchema),
    defaultValues: { name: '', notes: '', isActive: true },
  });

  const machinesQuery = useQuery({
    queryKey: ['admin', 'server-machines'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/machine/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const installQuery = useQuery({
    queryKey: ['admin', 'machine-install', installModal?.machineId],
    queryFn: async () => {
      if (!installModal) throw new ApiRequestError('No machine');
      const [cmd, tok] = await Promise.all([
        unwrapEnvelope(
          await apiClient.GET('/api/v2/{secure_path}/server/machine/installCommand', {
            params: { path: adminPathParams(), query: { id: installModal.machineId } },
          }),
        ),
        unwrapEnvelope(
          await apiClient.GET('/api/v2/{secure_path}/server/machine/getToken', {
            params: { path: adminPathParams(), query: { id: installModal.machineId } },
          }),
        ),
      ]);
      return { command: cmd.command, token: tok.token };
    },
    enabled: installModal !== null,
  });

  const historyQuery = useQuery({
    queryKey: ['admin', 'machine-history', historyModal?.id],
    queryFn: async () => {
      if (!historyModal) throw new ApiRequestError('No machine');
      return unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/machine/history', {
          params: {
            path: adminPathParams(),
            query: { machine_id: historyModal.id, range_hours: 24, limit: 60 },
          },
        }),
      );
    },
    enabled: historyModal !== null,
  });

  const saveMutation = useMutation({
    mutationFn: async (values: MachineFormValues) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/machine/save', {
          params: { path: adminPathParams() },
          body: {
            id: editing?.id ?? null,
            name: values.name,
            notes: values.notes.trim() || null,
            is_active: values.isActive,
          },
        }),
      ),
    onSuccess: () => {
      setEditOpen(false);
      void queryClient.invalidateQueries({ queryKey: ['admin', 'server-machines'] });
      toast.success('节点机器信息已保存');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '保存失败');
    },
  });

  const rotateTokenMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/machine/resetToken', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'machine-install'] });
      toast.success('机器通讯 Token 已重置');
    },
  });

  const dropMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/machine/drop', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'server-machines'] });
      toast.success('机器已移除');
    },
  });

  const openEdit = (machine: Schemas['ServerMachineDto'] | null) => {
    setEditing(machine);
    form.reset({
      name: machine?.name ?? '',
      notes: machine?.notes ?? '',
      isActive: machine?.is_active ?? true,
    });
    setEditOpen(true);
  };

  const handleCopy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast.success('已复制到剪贴板');
    } catch {
      toast.error('复制失败');
    }
  };

  const columns = useMemo<ColumnDef<Schemas['ServerMachineDto']>[]>(
    () => [
      {
        accessorKey: 'id',
        header: 'ID',
        cell: ({ row }) => <span className="font-mono text-xs">#{row.original.id}</span>,
      },
      {
        accessorKey: 'name',
        header: '机器名称',
        cell: ({ row }) => (
          <div>
            <div className="font-medium text-foreground">{row.original.name}</div>
            {row.original.notes && (
              <div className="text-xs text-muted">{row.original.notes}</div>
            )}
          </div>
        ),
      },
      {
        accessorKey: 'is_active',
        header: '状态',
        cell: ({ row }) => (
          <span
            className={`inline-flex rounded px-2 py-0.5 text-xs font-medium ${
              row.original.is_active ? 'bg-success/15 text-success' : 'bg-subtle text-muted'
            }`}
          >
            {row.original.is_active ? '启用中' : '已停用'}
          </span>
        ),
      },
      {
        accessorKey: 'servers_count',
        header: '托管节点数',
      },
      {
        accessorKey: 'last_seen_at',
        header: '最近心跳',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">
            {formatDateTime(row.original.last_seen_at)}
          </span>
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
              variant="outline"
              size="sm"
              onClick={() =>
                setInstallModal({ machineId: row.original.id, name: row.original.name })
              }
            >
              <Terminal className="h-3.5 w-3.5" />
              <span>部署指令</span>
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => setHistoryModal(row.original)}
              title="查看负载趋势"
            >
              <Activity className="h-3.5 w-3.5" />
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => openEdit(row.original)}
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

  const chartData = useMemo(
    () =>
      (historyQuery.data ?? []).map((pt) => ({
        time: formatDateTime(pt.recorded_at).slice(11),
        cpu: Number(pt.cpu.toFixed(1)),
        memPct:
          pt.mem_total > 0 ? Number(((pt.mem_used / pt.mem_total) * 100).toFixed(1)) : 0,
      })),
    [historyQuery.data],
  );

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold text-foreground">整机节点托管</h1>
          <p className="text-xs text-secondary">
            统一管理多节点物理机/VPS 鉴权令牌、一键部署脚本与 CPU/内存历史负载曲线。
          </p>
        </div>

        <Button type="button" onClick={() => openEdit(null)}>
          <Plus className="h-4 w-4" />
          <span>添加托管机器</span>
        </Button>
      </div>

      <DataTable
        columns={columns}
        data={machinesQuery.data ?? []}
        isLoading={machinesQuery.isLoading}
      />

      {/* Create / Edit Machine Modal */}
      <Dialog open={editOpen} onOpenChange={setEditOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>{editing ? '编辑托管机器' : '添加托管机器'}</DialogTitle>
            <DialogDescription>创建后可获取专属通讯 Token 与一键安装命令。</DialogDescription>
          </DialogHeader>

          <form
            onSubmit={form.handleSubmit((vals) => saveMutation.mutate(vals))}
            className="space-y-4"
          >
            <div className="space-y-1.5">
              <Label>机器名称</Label>
              <Input placeholder="HK-BGP-Host-01" {...form.register('name')} />
            </div>

            <div className="space-y-1.5">
              <Label>运维备注 (选填)</Label>
              <Textarea rows={3} placeholder="机房、带宽或到期备注..." {...form.register('notes')} />
            </div>

            <div className="flex items-center justify-between">
              <Label>启用整机同步鉴权</Label>
              <Switch
                checked={form.watch('isActive')}
                onCheckedChange={(v) => form.setValue('isActive', v)}
              />
            </div>

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setEditOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saveMutation.isPending}>
                保存
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      {/* Install Command & Token Modal */}
      <Dialog
        open={installModal !== null}
        onOpenChange={(open) => {
          if (!open) setInstallModal(null);
        }}
      >
        <DialogContent className="max-w-xl">
          <DialogHeader>
            <DialogTitle>整机部署凭证 — {installModal?.name}</DialogTitle>
            <DialogDescription>
              在目标 Linux 服务器以 root 权限执行下方一键安装命令即可接入面板。
            </DialogDescription>
          </DialogHeader>

          {installQuery.isLoading || !installQuery.data ? (
            <p className="py-4 text-sm text-secondary">正在生成部署指令...</p>
          ) : (
            <div className="space-y-4">
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <Label>专属 Machine Token</Label>
                  {installModal && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      disabled={rotateTokenMutation.isPending}
                      onClick={() => rotateTokenMutation.mutate(installModal.machineId)}
                    >
                      <KeyRound className="h-3.5 w-3.5" />
                      <span>轮换 Token</span>
                    </Button>
                  )}
                </div>
                <div className="flex items-center gap-2">
                  <Input readOnly value={installQuery.data.token} className="font-mono text-xs" />
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => void handleCopy(installQuery.data.token)}
                  >
                    <Copy className="h-3.5 w-3.5" />
                  </Button>
                </div>
              </div>

              <div className="space-y-1.5">
                <Label>一键部署命令</Label>
                <pre className="whitespace-pre-wrap break-all rounded-lg border border-border bg-subtle p-3 font-mono text-xs text-foreground">
                  {installQuery.data.command}
                </pre>
                <Button
                  type="button"
                  className="w-full"
                  onClick={() => void handleCopy(installQuery.data.command)}
                >
                  <Copy className="h-4 w-4" />
                  <span>复制一键部署命令</span>
                </Button>
              </div>
            </div>
          )}
        </DialogContent>
      </Dialog>

      {/* Load History Chart Modal */}
      <Dialog
        open={historyModal !== null}
        onOpenChange={(open) => {
          if (!open) setHistoryModal(null);
        }}
      >
        <DialogContent className="max-w-2xl">
          <DialogHeader>
            <DialogTitle>近 24 小时系统负载 — {historyModal?.name}</DialogTitle>
            <DialogDescription>CPU 占用率与内存使用率历史采样曲线。</DialogDescription>
          </DialogHeader>

          {chartData.length === 0 ? (
            <p className="py-10 text-center text-sm text-secondary">暂无近期负载上报记录</p>
          ) : (
            <div className="h-64 w-full">
              <ResponsiveContainer width="100%" height="100%">
                <LineChart data={chartData}>
                  <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" />
                  <XAxis dataKey="time" tick={{ fontSize: 11, fill: 'var(--secondary)' }} />
                  <YAxis domain={[0, 100]} tick={{ fontSize: 11, fill: 'var(--secondary)' }} />
                  <Tooltip
                    contentStyle={{
                      backgroundColor: 'var(--surface)',
                      borderColor: 'var(--border)',
                      borderRadius: '0.5rem',
                      fontSize: '12px',
                    }}
                  />
                  <Line
                    type="monotone"
                    dataKey="cpu"
                    name="CPU (%)"
                    stroke="#3b82f6"
                    strokeWidth={2}
                    dot={false}
                  />
                  <Line
                    type="monotone"
                    dataKey="memPct"
                    name="内存 (%)"
                    stroke="#10b981"
                    strokeWidth={2}
                    dot={false}
                  />
                </LineChart>
              </ResponsiveContainer>
            </div>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
