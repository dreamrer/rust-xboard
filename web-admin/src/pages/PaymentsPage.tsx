import {
  closestCenter,
  DndContext,
  type DragEndEvent,
  PointerSensor,
  useSensor,
  useSensors,
} from '@dnd-kit/core';
import {
  arrayMove,
  SortableContext,
  useSortable,
  verticalListSortingStrategy,
} from '@dnd-kit/sortable';
import { CSS } from '@dnd-kit/utilities';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Copy, Edit3, GripVertical, Plus, Trash2 } from 'lucide-react';
import { type FormEvent, useEffect, useState } from 'react';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/controls';
import {
  Dialog,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DrawerContent,
} from '@/components/ui/dialog';
import { Input, Select } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { centsToYuanString, formatCents, parseYuanToCents } from '@/lib/format';
import { useToast } from '@/providers/toast';

function SortablePaymentRow({
  item,
  onToggle,
  onEdit,
  onDelete,
  onCopyUrl,
}: {
  item: Schemas['AdminPaymentDto'];
  onToggle: (id: number) => void;
  onEdit: (item: Schemas['AdminPaymentDto']) => void;
  onDelete: (id: number) => void;
  onCopyUrl: (url: string) => void;
}) {
  const { attributes, listeners, setNodeRef, transform, transition } = useSortable({
    id: item.id,
  });

  return (
    <tr
      ref={setNodeRef}
      style={{ transform: CSS.Transform.toString(transform), transition }}
      className="hover:bg-subtle/35 transition-colors duration-150"
    >
      <td className="px-3 py-3 w-10">
        <button
          type="button"
          className="text-muted hover:text-foreground cursor-grab active:cursor-grabbing"
          {...attributes}
          {...listeners}
        >
          <GripVertical className="h-4 w-4" />
        </button>
      </td>
      <td className="px-3 py-3 font-mono text-xs text-secondary">#{item.id}</td>
      <td className="px-3 py-3 font-medium text-foreground">{item.name}</td>
      <td className="px-3 py-3">
        <span className="rounded bg-brand-soft px-2 py-0.5 text-xs font-semibold text-brand">
          {item.payment}
        </span>
      </td>
      <td className="px-3 py-3 text-xs text-secondary">
        {item.handling_fee_fixed ? formatCents(item.handling_fee_fixed) : '¥0.00'} +{' '}
        {item.handling_fee_percent ?? 0}%
      </td>
      <td className="px-3 py-3">
        <button
          type="button"
          onClick={() => onCopyUrl(item.notify_url)}
          className="inline-flex items-center gap-1.5 font-mono text-xs text-brand hover:underline cursor-pointer"
        >
          <Copy className="h-3 w-3" />
          <span>复制异步回调 URL</span>
        </button>
      </td>
      <td className="px-3 py-3">
        <Switch checked={item.enable} onCheckedChange={() => onToggle(item.id)} />
      </td>
      <td className="px-3 py-3 text-right">
        <div className="inline-flex items-center gap-1">
          <Button type="button" variant="ghost" size="icon" onClick={() => onEdit(item)}>
            <Edit3 className="h-3.5 w-3.5" />
          </Button>
          <Button type="button" variant="ghost" size="icon" onClick={() => onDelete(item.id)}>
            <Trash2 className="h-3.5 w-3.5 text-danger" />
          </Button>
        </div>
      </td>
    </tr>
  );
}

export function PaymentsPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [items, setItems] = useState<Schemas['AdminPaymentDto'][]>([]);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [editing, setEditing] = useState<Schemas['AdminPaymentDto'] | null>(null);

  const [name, setName] = useState('');
  const [driver, setDriver] = useState('AlipayF2f');
  const [icon, setIcon] = useState('');
  const [notifyDomain, setNotifyDomain] = useState('');
  const [feeFixedYuan, setFeeFixedYuan] = useState('');
  const [feePercent, setFeePercent] = useState('');
  const [driverConfig, setDriverConfig] = useState<Record<string, string>>({});

  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 5 } }));

  const paymentsQuery = useQuery({
    queryKey: ['admin', 'payments'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/payment/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const methodsQuery = useQuery({
    queryKey: ['admin', 'payment-drivers'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/payment/getPaymentMethods', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const formSchemaQuery = useQuery({
    queryKey: ['admin', 'payment-form', driver, editing?.id ?? null],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/payment/getPaymentForm', {
          params: { path: adminPathParams() },
          body: { payment: driver, id: editing?.id ?? null },
        }),
      ),
    enabled: drawerOpen && Boolean(driver),
  });

  useEffect(() => {
    if (paymentsQuery.data) setItems(paymentsQuery.data);
  }, [paymentsQuery.data]);

  useEffect(() => {
    if (!formSchemaQuery.data) return;
    const nextCfg: Record<string, string> = {};
    const existingObj =
      editing &&
      editing.payment === driver &&
      typeof editing.config === 'object' &&
      editing.config !== null
        ? (editing.config as Record<string, unknown>)
        : {};

    for (const [key, meta] of Object.entries(formSchemaQuery.data)) {
      const existingVal = existingObj[key] ?? meta.value;
      nextCfg[key] =
        typeof existingVal === 'string'
          ? existingVal
          : existingVal !== null && existingVal !== undefined
            ? String(existingVal)
            : '';
    }
    setDriverConfig(nextCfg);
  }, [driver, editing, formSchemaQuery.data]);

  const invalidate = () => {
    void queryClient.invalidateQueries({ queryKey: ['admin', 'payments'] });
  };

  const sortMutation = useMutation({
    mutationFn: async (ids: number[]) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/payment/sort', {
          params: { path: adminPathParams() },
          body: { ids },
        }),
      ),
    onSuccess: () => {
      invalidate();
      toast.success('支付方式排序已保存');
    },
  });

  const toggleMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/payment/show', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: invalidate,
  });

  const dropMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/payment/drop', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      invalidate();
      toast.success('支付通道已删除');
    },
  });

  const saveMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/payment/save', {
          params: { path: adminPathParams() },
          body: {
            id: editing?.id ?? null,
            name: name.trim(),
            payment: driver,
            icon: icon.trim() || null,
            notify_domain: notifyDomain.trim() || null,
            handling_fee_fixed: feeFixedYuan.trim() ? parseYuanToCents(feeFixedYuan) : null,
            handling_fee_percent: feePercent.trim() || null,
            config: driverConfig,
          },
        }),
      ),
    onSuccess: () => {
      setDrawerOpen(false);
      invalidate();
      toast.success('支付通道配置已保存');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '保存失败');
    },
  });

  const openModal = (item: Schemas['AdminPaymentDto'] | null) => {
    setEditing(item);
    setName(item?.name ?? '');
    setDriver(item?.payment ?? methodsQuery.data?.[0] ?? 'AlipayF2f');
    setIcon(item?.icon ?? '');
    setNotifyDomain(item?.notify_domain ?? '');
    setFeeFixedYuan(item?.handling_fee_fixed ? centsToYuanString(item.handling_fee_fixed) : '');
    setFeePercent(
      item?.handling_fee_percent !== null && item?.handling_fee_percent !== undefined
        ? String(item.handling_fee_percent)
        : '',
    );
    setDrawerOpen(true);
  };

  const handleDragEnd = (e: DragEndEvent) => {
    const { active, over } = e;
    if (!over || active.id === over.id) return;
    const oldIdx = items.findIndex((i) => i.id === active.id);
    const newIdx = items.findIndex((i) => i.id === over.id);
    if (oldIdx < 0 || newIdx < 0) return;
    const next = arrayMove(items, oldIdx, newIdx);
    setItems(next);
    sortMutation.mutate(next.map((i) => i.id));
  };

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    saveMutation.mutate();
  };

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold text-foreground">支付网关动态配置</h1>
          <p className="text-xs text-secondary">
            内置 AlipayF2f、EPay、Stripe、BTCPay、Coinbase、CoinPayments、MGate 强类型验签驱动。
          </p>
        </div>

        <Button type="button" onClick={() => openModal(null)}>
          <Plus className="h-4 w-4" />
          <span>添加支付通道</span>
        </Button>
      </div>

      <div className="overflow-hidden rounded-xl border border-border bg-surface">
        <div className="overflow-x-auto">
          <DndContext
            sensors={sensors}
            collisionDetection={closestCenter}
            onDragEnd={handleDragEnd}
          >
            <table className="w-full text-left text-sm">
              <thead>
                <tr className="border-b border-border bg-subtle/45 text-xs font-medium text-secondary">
                  <th className="px-3 py-3 w-10" />
                  <th className="px-3 py-3">ID</th>
                  <th className="px-3 py-3">显示名称</th>
                  <th className="px-3 py-3">支付驱动</th>
                  <th className="px-3 py-3">通道手续费</th>
                  <th className="px-3 py-3">Webhook 回调地址</th>
                  <th className="px-3 py-3">启用</th>
                  <th className="px-3 py-3 text-right">操作</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border tabular-nums">
                {items.length === 0 ? (
                  <tr>
                    <td colSpan={8} className="px-4 py-10 text-center text-secondary">
                      暂无已配置的支付网关
                    </td>
                  </tr>
                ) : (
                  <SortableContext
                    items={items.map((i) => i.id)}
                    strategy={verticalListSortingStrategy}
                  >
                    {items.map((item) => (
                      <SortablePaymentRow
                        key={item.id}
                        item={item}
                        onToggle={(id) => toggleMutation.mutate(id)}
                        onEdit={openModal}
                        onDelete={(id) => dropMutation.mutate(id)}
                        onCopyUrl={async (url) => {
                          await navigator.clipboard.writeText(url);
                          toast.success('回调地址已复制');
                        }}
                      />
                    ))}
                  </SortableContext>
                )}
              </tbody>
            </table>
          </DndContext>
        </div>
      </div>

      <Dialog open={drawerOpen} onOpenChange={setDrawerOpen}>
        <DrawerContent className="max-w-xl">
          <DialogHeader>
            <DialogTitle>{editing ? '编辑支付网关' : '添加支付网关'}</DialogTitle>
            <DialogDescription>
              选择支付驱动后自动渲染该渠道所需的商户密钥、公钥与签名参数。
            </DialogDescription>
          </DialogHeader>

          <form onSubmit={handleSubmit} className="mt-5 space-y-4">
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label>前端展示名称</Label>
                <Input
                  required
                  placeholder="支付宝扫码 / USDT 加密货币"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                />
              </div>

              <div className="space-y-1.5">
                <Label>支付渠道驱动</Label>
                <Select value={driver} onChange={(e) => setDriver(e.target.value)}>
                  {(methodsQuery.data ?? ['AlipayF2f', 'EPay', 'Stripe', 'BTCPay', 'Coinbase', 'CoinPayments', 'MGate']).map(
                    (m) => (
                      <option key={m} value={m}>
                        {m}
                      </option>
                    ),
                  )}
                </Select>
              </div>

              <div className="space-y-1.5">
                <Label>固定手续费 (元，选填)</Label>
                <Input
                  placeholder="0.00"
                  value={feeFixedYuan}
                  onChange={(e) => setFeeFixedYuan(e.target.value)}
                />
              </div>

              <div className="space-y-1.5">
                <Label>百分比手续费 (% ，选填)</Label>
                <Input
                  placeholder="2.5"
                  value={feePercent}
                  onChange={(e) => setFeePercent(e.target.value)}
                />
              </div>

              <div className="space-y-1.5">
                <Label>图标 URL (选填)</Label>
                <Input value={icon} onChange={(e) => setIcon(e.target.value)} />
              </div>

              <div className="space-y-1.5">
                <Label>自定义异步回调域名 (notify_domain，选填)</Label>
                <Input
                  placeholder="https://pay-callback.example.com"
                  value={notifyDomain}
                  onChange={(e) => setNotifyDomain(e.target.value)}
                />
              </div>
            </div>

            {/* Dynamic Driver Credential Fields */}
            <div className="space-y-3 border-t border-border pt-4">
              <h3 className="text-xs font-semibold text-foreground uppercase">
                {driver} 渠道专属密钥参数
              </h3>

              {formSchemaQuery.isLoading ? (
                <p className="text-xs text-secondary">正在加载驱动表单结构...</p>
              ) : (
                Object.entries(formSchemaQuery.data ?? {}).map(([fieldKey, meta]) => (
                  <div key={fieldKey} className="space-y-1.5">
                    <Label>{meta.label || fieldKey}</Label>
                    {meta.type === 'select' && meta.options.length > 0 ? (
                      <Select
                        value={driverConfig[fieldKey] ?? ''}
                        onChange={(e) =>
                          setDriverConfig((prev) => ({ ...prev, [fieldKey]: e.target.value }))
                        }
                      >
                        {meta.options.map((opt) => {
                          const strOpt = String(opt);
                          return (
                            <option key={strOpt} value={strOpt}>
                              {strOpt}
                            </option>
                          );
                        })}
                      </Select>
                    ) : (
                      <Input
                        placeholder={meta.placeholder || fieldKey}
                        className="font-mono text-xs"
                        value={driverConfig[fieldKey] ?? ''}
                        onChange={(e) =>
                          setDriverConfig((prev) => ({ ...prev, [fieldKey]: e.target.value }))
                        }
                      />
                    )}
                    {meta.description && (
                      <p className="text-[11px] text-muted">{meta.description}</p>
                    )}
                  </div>
                ))
              )}
            </div>

            <div className="flex justify-end gap-2 border-t border-border pt-4">
              <Button type="button" variant="outline" onClick={() => setDrawerOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saveMutation.isPending}>
                保存支付网关
              </Button>
            </div>
          </form>
        </DrawerContent>
      </Dialog>
    </div>
  );
}
