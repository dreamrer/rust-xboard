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
import { zodResolver } from '@hookform/resolvers/zod';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Edit3, GripVertical, Plus, Trash2 } from 'lucide-react';
import { useEffect, useState } from 'react';
import { useForm } from 'react-hook-form';
import { z } from 'zod';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { ActionToolbar } from '@/components/ui/action-toolbar';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/controls';
import {
  Dialog,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DrawerContent,
} from '@/components/ui/dialog';
import { FormSelect, Input, Textarea } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  centsToYuanString,
  formatCents,
  PLAN_PERIOD_KEYS,
  PLAN_PERIOD_LABELS,
  parseYuanToCents,
} from '@/lib/format';
import { useToast } from '@/providers/toast';
import { Glass } from "glisse";


const planFormSchema = z.object({
  name: z.string().trim().min(1, '请输入套餐名称'),
  groupId: z.string(),
  transferEnableGb: z.coerce.number<number>().int().min(1, '流量配额至少 1 GB'),
  speedLimit: z.string(),
  deviceLimit: z.string(),
  capacityLimit: z.string(),
  resetTrafficMethod: z.string(),
  tagsText: z.string(),
  content: z.string(),
  forceUpdate: z.boolean(),
  month_price: z.string(),
  quarter_price: z.string(),
  half_year_price: z.string(),
  year_price: z.string(),
  two_year_price: z.string(),
  three_year_price: z.string(),
  onetime_price: z.string(),
  reset_price: z.string(),
});

type PlanFormValues = z.infer<typeof planFormSchema>;

function SortablePlanRow({
  plan,
  onQuickUpdate,
  onEdit,
  onDelete,
}: {
  plan: Schemas['AdminPlanDto'];
  onQuickUpdate: (id: number, patch: { show?: boolean; sell?: boolean; renew?: boolean }) => void;
  onEdit: (plan: Schemas['AdminPlanDto']) => void;
  onDelete: (id: number) => void;
}) {
  const { attributes, listeners, setNodeRef, transform, transition } = useSortable({
    id: plan.id,
  });

  const firstPriceEntry = Object.entries(plan.prices)[0];

  return (
    <tr
      ref={setNodeRef}
      style={{ transform: CSS.Transform.toString(transform), transition }}
      className="hover:bg-subtle/35 transition-colors duration-150"
    >
      <td className="px-3 py-3 w-10">
        <Button
          type="button"
          variant="ghost"
          size="icon"
          icon={<GripVertical />}
          aria-label="拖拽排序"
          className="cursor-grab active:cursor-grabbing"
          {...attributes}
          {...listeners}
        />
      </td>
      <td className="px-3 py-3 font-mono text-xs text-secondary">#{plan.id}</td>
      <td className="px-3 py-3">
        <div className="font-medium text-foreground">{plan.name}</div>
        <div className="text-xs text-muted">{plan.group?.name ?? '未绑定权限组'}</div>
      </td>
      <td className="px-3 py-3 font-medium text-foreground">{plan.transfer_enable} GB</td>
      <td className="px-3 py-3 text-xs text-secondary">
        {firstPriceEntry
          ? `${formatCents(firstPriceEntry[1])} / ${PLAN_PERIOD_LABELS[firstPriceEntry[0]] ?? firstPriceEntry[0]}`
          : '—'}
      </td>
      <td className="px-3 py-3 text-xs">
        <span className="font-semibold text-foreground">{plan.active_users_count}</span>
        <span className="text-muted"> / {plan.users_count}</span>
      </td>
      <td className="px-3 py-3">
        <Switch
          checked={plan.show}
          onCheckedChange={(v) => onQuickUpdate(plan.id, { show: v })}
        />
      </td>
      <td className="px-3 py-3">
        <Switch
          checked={plan.sell}
          onCheckedChange={(v) => onQuickUpdate(plan.id, { sell: v })}
        />
      </td>
      <td className="px-3 py-3">
        <Switch
          checked={plan.renew}
          onCheckedChange={(v) => onQuickUpdate(plan.id, { renew: v })}
        />
      </td>
      <td className="px-3 py-3 text-right">
        <ActionToolbar
          label={`套餐 ${plan.name} 操作`}
          items={[
            { label: '编辑套餐', icon: <Edit3 />, onSelect: () => onEdit(plan) },
            { label: '删除套餐', icon: <Trash2 className="text-danger" />, onSelect: () => onDelete(plan.id) },
          ]}
        />
      </td>
    </tr>
  );
}

export function PlansPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [plans, setPlans] = useState<Schemas['AdminPlanDto'][]>([]);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [editing, setEditing] = useState<Schemas['AdminPlanDto'] | null>(null);

  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 5 } }));

  const form = useForm<PlanFormValues>({
    resolver: zodResolver(planFormSchema),
    defaultValues: {
      name: '',
      groupId: '',
      transferEnableGb: 100,
      speedLimit: '',
      deviceLimit: '',
      capacityLimit: '',
      resetTrafficMethod: '',
      tagsText: '',
      content: '',
      forceUpdate: false,
      month_price: '',
      quarter_price: '',
      half_year_price: '',
      year_price: '',
      two_year_price: '',
      three_year_price: '',
      onetime_price: '',
      reset_price: '',
    },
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

  const groupsQuery = useQuery({
    queryKey: ['admin', 'server-groups'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/group/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  useEffect(() => {
    if (plansQuery.data) setPlans(plansQuery.data);
  }, [plansQuery.data]);

  const invalidate = () => {
    void queryClient.invalidateQueries({ queryKey: ['admin', 'plans'] });
  };

  const sortMutation = useMutation({
    mutationFn: async (ids: number[]) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/plan/sort', {
          params: { path: adminPathParams() },
          body: { ids },
        }),
      ),
    onSuccess: () => {
      invalidate();
      toast.success('套餐排序已更新');
    },
  });

  const quickUpdateMutation = useMutation({
    mutationFn: async ({
      id,
      patch,
    }: {
      id: number;
      patch: { show?: boolean; sell?: boolean; renew?: boolean };
    }) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/plan/update', {
          params: { path: adminPathParams() },
          body: { id, ...patch },
        }),
      ),
    onSuccess: invalidate,
  });

  const saveMutation = useMutation({
    mutationFn: async (values: PlanFormValues) => {
      const prices: Record<string, string | null> = {};
      for (const periodKey of PLAN_PERIOD_KEYS) {
        const raw = values[periodKey].trim();
        if (!raw) {
          prices[periodKey] = null;
          continue;
        }
        const validatedCents = parseYuanToCents(raw);
        if (validatedCents === null || validatedCents < 0) {
          throw new ApiRequestError(`${PLAN_PERIOD_LABELS[periodKey] ?? periodKey} 价格格式不正确`);
        }
        // Backend `plan/save` normalizes yuan decimal strings into exact integer cents.
        prices[periodKey] = raw;
      }

      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/plan/save', {
          params: { path: adminPathParams() },
          body: {
            id: editing?.id ?? null,
            name: values.name,
            group_id: values.groupId ? Number.parseInt(values.groupId, 10) : null,
            transfer_enable: values.transferEnableGb,
            speed_limit: values.speedLimit.trim()
              ? Number.parseInt(values.speedLimit, 10)
              : null,
            device_limit: values.deviceLimit.trim()
              ? Number.parseInt(values.deviceLimit, 10)
              : null,
            capacity_limit: values.capacityLimit.trim()
              ? Number.parseInt(values.capacityLimit, 10)
              : null,
            reset_traffic_method: values.resetTrafficMethod
              ? Number.parseInt(values.resetTrafficMethod, 10)
              : null,
            tags: values.tagsText
              .split(',')
              .map((t) => t.trim())
              .filter(Boolean),
            content: values.content,
            prices,
            force_update: values.forceUpdate,
          },
        }),
      );
    },
    onSuccess: () => {
      setDrawerOpen(false);
      invalidate();
      toast.success('套餐配置已保存');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '保存套餐失败');
    },
  });

  const dropMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/plan/drop', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      invalidate();
      toast.success('套餐已删除');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '删除失败');
    },
  });

  const openDrawer = (plan: Schemas['AdminPlanDto'] | null) => {
    setEditing(plan);
    form.reset({
      name: plan?.name ?? '',
      groupId: plan?.group_id ? String(plan.group_id) : '',
      transferEnableGb: plan?.transfer_enable ?? 100,
      speedLimit: plan?.speed_limit ? String(plan.speed_limit) : '',
      deviceLimit: plan?.device_limit ? String(plan.device_limit) : '',
      capacityLimit: plan?.capacity_limit ? String(plan.capacity_limit) : '',
      resetTrafficMethod:
        plan?.reset_traffic_method !== null && plan?.reset_traffic_method !== undefined
          ? String(plan.reset_traffic_method)
          : '',
      tagsText: plan?.tags.join(', ') ?? '',
      content: plan?.content ?? '',
      forceUpdate: false,
      month_price: centsToYuanString(plan?.prices.monthly ?? plan?.prices.month_price),
      quarter_price: centsToYuanString(plan?.prices.quarterly ?? plan?.prices.quarter_price),
      half_year_price: centsToYuanString(plan?.prices.half_yearly ?? plan?.prices.half_year_price),
      year_price: centsToYuanString(plan?.prices.yearly ?? plan?.prices.year_price),
      two_year_price: centsToYuanString(plan?.prices.two_yearly ?? plan?.prices.two_year_price),
      three_year_price: centsToYuanString(plan?.prices.three_yearly ?? plan?.prices.three_year_price),
      onetime_price: centsToYuanString(plan?.prices.onetime ?? plan?.prices.onetime_price),
      reset_price: centsToYuanString(plan?.prices.reset_traffic ?? plan?.prices.reset_price),
    });
    setDrawerOpen(true);
  };

  const handleDragEnd = (e: DragEndEvent) => {
    const { active, over } = e;
    if (!over || active.id === over.id) return;
    const oldIdx = plans.findIndex((p) => p.id === active.id);
    const newIdx = plans.findIndex((p) => p.id === over.id);
    if (oldIdx < 0 || newIdx < 0) return;
    const next = arrayMove(plans, oldIdx, newIdx);
    setPlans(next);
    sortMutation.mutate(next.map((p) => p.id));
  };

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold text-foreground">订阅套餐管理</h1>
          <p className="text-xs text-secondary">
            所有周期价格在存储层自动以整数分 (i64) 精确计算，支持一键将变更同步至存量订户。
          </p>
        </div>

        <Button type="button" onClick={() => openDrawer(null)}>
          <Plus className="h-4 w-4" />
          <span>新建套餐</span>
        </Button>
      </div>

      <Glass variant="regular" className="overflow-hidden rounded-xl">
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
                  <th className="px-3 py-3">套餐名称 / 权限组</th>
                  <th className="px-3 py-3">流量配额</th>
                  <th className="px-3 py-3">起始定价</th>
                  <th className="px-3 py-3">有效/总用户</th>
                  <th className="px-3 py-3">展示</th>
                  <th className="px-3 py-3">开售</th>
                  <th className="px-3 py-3">可续费</th>
                  <th className="px-3 py-3 text-right">操作</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border tabular-nums">
                {plans.length === 0 ? (
                  <tr>
                    <td colSpan={10} className="px-4 py-10 text-center text-secondary">
                      暂无订阅套餐
                    </td>
                  </tr>
                ) : (
                  <SortableContext
                    items={plans.map((p) => p.id)}
                    strategy={verticalListSortingStrategy}
                  >
                    {plans.map((plan) => (
                      <SortablePlanRow
                        key={plan.id}
                        plan={plan}
                        onQuickUpdate={(id, patch) => quickUpdateMutation.mutate({ id, patch })}
                        onEdit={openDrawer}
                        onDelete={(id) => dropMutation.mutate(id)}
                      />
                    ))}
                  </SortableContext>
                )}
              </tbody>
            </table>
          </DndContext>
        </div>
      </Glass>

      <Dialog open={drawerOpen} onOpenChange={setDrawerOpen}>
        <DrawerContent className="max-w-2xl">
          <DialogHeader>
            <DialogTitle>{editing ? `编辑套餐 #${editing.id}` : '新建订阅套餐'}</DialogTitle>
            <DialogDescription>留空的付款周期代表不提供该周期选项。</DialogDescription>
          </DialogHeader>

          <form
            onSubmit={form.handleSubmit((vals) => saveMutation.mutate(vals))}
            className="mt-5 space-y-5 pb-6"
          >
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div className="space-y-1.5">
                <Label>套餐名称</Label>
                <Input placeholder="Pro 全球高速计划" {...form.register('name')} />
              </div>

              <div className="space-y-1.5">
                <Label>绑定节点权限组</Label>
                <FormSelect control={form.control} name="groupId">
                  <option value="">请选择权限组</option>
                  {(groupsQuery.data ?? []).map((g) => (
                    <option key={g.id} value={String(g.id)}>
                      {g.name}
                    </option>
                  ))}
                </FormSelect>
              </div>

              <div className="space-y-1.5">
                <Label>月度/总流量配额 (GB)</Label>
                <Input type="number" className="tabular-nums" {...form.register('transferEnableGb')} />
              </div>

              <div className="space-y-1.5">
                <Label>流量重置策略</Label>
                <FormSelect control={form.control} name="resetTrafficMethod">
                  <option value="">跟随系统全局设置</option>
                  <option value="0">每月 1 号重置</option>
                  <option value="1">按订单日按月重置</option>
                  <option value="2">不重置流量（一次性）</option>
                  <option value="3">每年 1 月 1 日重置</option>
                  <option value="4">按订单日按年重置</option>
                </FormSelect>
              </div>

              <div className="grid grid-cols-3 gap-2 sm:col-span-2">
                <div className="space-y-1.5">
                  <Label>限速 (Mbps，空=不限)</Label>
                  <Input type="number" {...form.register('speedLimit')} />
                </div>
                <div className="space-y-1.5">
                  <Label>设备上限 (空=不限)</Label>
                  <Input type="number" {...form.register('deviceLimit')} />
                </div>
                <div className="space-y-1.5">
                  <Label>库存容量上限</Label>
                  <Input type="number" {...form.register('capacityLimit')} />
                </div>
              </div>

              <div className="space-y-1.5 sm:col-span-2">
                <Label>套餐推荐标签 (逗号分隔)</Label>
                <Input placeholder="热门, 4K 流媒体" {...form.register('tagsText')} />
              </div>
            </div>

            {/* 8 Period Prices */}
            <div className="space-y-3 border-t border-border pt-4">
              <h3 className="text-xs font-semibold text-foreground">
                各周期销售定价（单位：元，留空则不启用该周期）
              </h3>
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                {PLAN_PERIOD_KEYS.map((key) => (
                  <div key={key} className="space-y-1">
                    <Label>{PLAN_PERIOD_LABELS[key]}</Label>
                    <Input
                      inputMode="decimal"
                      placeholder="未启用"
                      className="tabular-nums"
                      {...form.register(key)}
                    />
                  </div>
                ))}
              </div>
            </div>

            <div className="space-y-1.5 border-t border-border pt-4">
              <Label>套餐权益说明 (支持 Markdown 语法)</Label>
              <Textarea
                rows={5}
                placeholder={'- 全线 IEPL 专线接入\n- 原生解锁 Netflix / Disney+ / ChatGPT'}
                {...form.register('content')}
              />
            </div>

            {editing && (
              <label className="flex items-center gap-2 rounded-lg border border-border bg-subtle/40 p-3 text-xs font-medium cursor-pointer">
                <Switch
                  checked={form.watch('forceUpdate')}
                  onCheckedChange={(v) => form.setValue('forceUpdate', v)}
                />
                <span>保存时强制同步更新所有当前持有该套餐用户的流量上限、限速与权限组</span>
              </label>
            )}

            <div className="flex justify-end gap-2 border-t border-border pt-4">
              <Button type="button" variant="outline" onClick={() => setDrawerOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saveMutation.isPending}>
                保存套餐
              </Button>
            </div>
          </form>
        </DrawerContent>
      </Dialog>
    </div>
  );
}
