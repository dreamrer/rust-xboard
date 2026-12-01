import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ColumnDef } from '@tanstack/react-table';
import { Download, Edit3, Plus, Trash2 } from 'lucide-react';
import { type FormEvent, useMemo, useState } from 'react';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  fetchAdminAttachment,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { Switch, Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/controls';
import { DataTable } from '@/components/ui/data-table';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input, Select } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  centsToYuanString,
  dateInputToUnix,
  formatCents,
  formatDate,
  formatDateTime,
  parseYuanToCents,
  unixToDateInput,
} from '@/lib/format';
import { downloadTextFile } from '@/lib/utils';
import { useToast } from '@/providers/toast';

export function MarketingPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  // Coupon state
  const [couponPage, setCouponPage] = useState(1);
  const [couponOpen, setCouponOpen] = useState(false);
  const [editingCoupon, setEditingCoupon] = useState<Schemas['AdminCouponDto'] | null>(null);
  const [cName, setCName] = useState('');
  const [cCode, setCCode] = useState('');
  const [cType, setCType] = useState<'1' | '2'>('1');
  const [cValueInput, setCValueInput] = useState('');
  const [cStartDate, setCStartDate] = useState('');
  const [cEndDate, setCEndDate] = useState('');
  const [cLimitUse, setCLimitUse] = useState('');
  const [cLimitPerUser, setCLimitPerUser] = useState('');
  const [cGenerateCount, setCGenerateCount] = useState('1');

  // Gift Card state
  const [tplOpen, setTplOpen] = useState(false);
  const [tplName, setTplName] = useState('');
  const [tplType, setTplType] = useState('1');
  const [tplBalanceYuan, setTplBalanceYuan] = useState('10');
  const [tplTrafficGb, setTplTrafficGb] = useState('50');
  const [tplExpireDays, setTplExpireDays] = useState('30');
  const [tplPlanId, setTplPlanId] = useState('');

  const [genCodeOpen, setGenCodeOpen] = useState(false);
  const [genTplId, setGenTplId] = useState('');
  const [genCount, setGenCount] = useState('10');
  const [genPrefix, setGenPrefix] = useState('XB');
  const [genMaxUsage, setGenMaxUsage] = useState('1');
  const [genCsv, setGenCsv] = useState(false);

  const [codesPage, setCodesPage] = useState(1);

  const couponsQuery = useQuery({
    queryKey: ['admin', 'coupons', couponPage],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/coupon/fetch', {
          params: { path: adminPathParams() },
          body: { current: couponPage, page_size: 15 },
        }),
      ),
  });

  const giftStatsQuery = useQuery({
    queryKey: ['admin', 'gift-stats'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/gift-card/statistics', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const templatesQuery = useQuery({
    queryKey: ['admin', 'gift-templates'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/gift-card/templates', {
          params: { path: adminPathParams(), query: { page: 1, per_page: 50 } },
        }),
      ),
  });

  const codesQuery = useQuery({
    queryKey: ['admin', 'gift-codes', codesPage],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/gift-card/codes', {
          params: { path: adminPathParams(), query: { page: codesPage, per_page: 15 } },
        }),
      ),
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

  const openCouponModal = (item: Schemas['AdminCouponDto'] | null) => {
    setEditingCoupon(item);
    const nowSec = Math.floor(Date.now() / 1000);
    setCName(item?.name ?? '');
    setCCode(item?.code ?? '');
    setCType(item?.type === 2 ? '2' : '1');
    setCValueInput(
      item
        ? item.type === 1
          ? centsToYuanString(item.value)
          : String(item.value)
        : '10',
    );
    setCStartDate(unixToDateInput(item?.started_at ?? nowSec));
    setCEndDate(unixToDateInput(item?.ended_at ?? nowSec + 30 * 86400));
    setCLimitUse(item?.limit_use ? String(item.limit_use) : '');
    setCLimitPerUser(item?.limit_use_with_user ? String(item.limit_use_with_user) : '');
    setCGenerateCount('1');
    setCouponOpen(true);
  };

  const handleSaveCoupon = async (e: FormEvent) => {
    e.preventDefault();
    const numericType = Number.parseInt(cType, 10);
    const val =
      numericType === 1
        ? (parseYuanToCents(cValueInput) ?? 0)
        : Number.parseInt(cValueInput, 10) || 0;
    const startSec = dateInputToUnix(cStartDate) ?? Math.floor(Date.now() / 1000);
    const endSec = dateInputToUnix(cEndDate) ?? startSec + 30 * 86400;
    const count = editingCoupon ? 1 : Number.parseInt(cGenerateCount, 10) || 1;

    const payload = {
      id: editingCoupon?.id ?? null,
      name: cName.trim(),
      code: cCode.trim() || null,
      type: numericType,
      value: val,
      started_at: startSec,
      ended_at: endSec,
      limit_use: cLimitUse.trim() ? Number.parseInt(cLimitUse, 10) : null,
      limit_use_with_user: cLimitPerUser.trim() ? Number.parseInt(cLimitPerUser, 10) : null,
      generate_count: count > 1 ? count : null,
    };

    try {
      if (count > 1) {
        const csv = await fetchAdminAttachment('coupon/generate', {
          method: 'POST',
          body: payload,
        });
        downloadTextFile('coupons_batch.csv', csv);
      } else {
        unwrapEnvelope(
          await apiClient.POST('/api/v2/{secure_path}/coupon/generate', {
            params: { path: adminPathParams() },
            body: payload,
          }),
        );
      }
      setCouponOpen(false);
      void queryClient.invalidateQueries({ queryKey: ['admin', 'coupons'] });
      toast.success('优惠券已保存');
    } catch (err) {
      toast.error(err instanceof ApiRequestError ? err.message : '保存失败');
    }
  };

  const toggleCouponMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/coupon/show', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ['admin', 'coupons'] }),
  });

  const dropCouponMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/coupon/drop', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'coupons'] });
      toast.success('优惠券已删除');
    },
  });

  const createTplMutation = useMutation({
    mutationFn: async () => {
      const cardType = Number.parseInt(tplType, 10);
      const rewards: Record<string, unknown> = {};
      if (cardType === 1) {
        rewards.balance = parseYuanToCents(tplBalanceYuan) ?? 0;
      } else if (cardType === 2) {
        rewards.plan_id = Number.parseInt(tplPlanId, 10) || 1;
        rewards.expire_days = Number.parseInt(tplExpireDays, 10) || 30;
      } else if (cardType === 3) {
        rewards.transfer_enable = Number.parseInt(tplTrafficGb, 10) || 50;
      } else {
        rewards.reset_traffic = true;
      }

      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/gift-card/create-template', {
          params: { path: adminPathParams() },
          body: {
            name: tplName.trim(),
            type: cardType,
            status: true,
            rewards,
          },
        }),
      );
    },
    onSuccess: () => {
      setTplOpen(false);
      void queryClient.invalidateQueries({ queryKey: ['admin', 'gift-templates'] });
      void queryClient.invalidateQueries({ queryKey: ['admin', 'gift-stats'] });
      toast.success('礼品卡模板已创建');
    },
    onError: (err) => toast.error(err instanceof ApiRequestError ? err.message : '创建失败'),
  });

  const deleteTplMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/gift-card/delete-template', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'gift-templates'] });
      toast.success('模板已删除');
    },
  });

  const handleGenerateGiftCodes = async (e: FormEvent) => {
    e.preventDefault();
    const payload = {
      template_id: Number.parseInt(genTplId, 10),
      count: Number.parseInt(genCount, 10) || 10,
      prefix: genPrefix.trim() || null,
      max_usage: Number.parseInt(genMaxUsage, 10) || 1,
      download_csv: genCsv,
    };
    try {
      if (genCsv) {
        const csv = await fetchAdminAttachment('gift-card/generate-codes', {
          method: 'POST',
          body: payload,
        });
        downloadTextFile('gift_cards.csv', csv);
      } else {
        unwrapEnvelope(
          await apiClient.POST('/api/v2/{secure_path}/gift-card/generate-codes', {
            params: { path: adminPathParams() },
            body: payload,
          }),
        );
      }
      setGenCodeOpen(false);
      void queryClient.invalidateQueries({ queryKey: ['admin', 'gift-codes'] });
      void queryClient.invalidateQueries({ queryKey: ['admin', 'gift-templates'] });
      void queryClient.invalidateQueries({ queryKey: ['admin', 'gift-stats'] });
      toast.success('礼品卡兑换码已批量生成');
    } catch (err) {
      toast.error(err instanceof ApiRequestError ? err.message : '生成兑换码失败');
    }
  };

  const deleteCodeMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/gift-card/delete-code', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'gift-codes'] });
      toast.success('兑换码已删除');
    },
  });

  const handleExportBatchTxt = async (batchId: string) => {
    try {
      const txt = await fetchAdminAttachment('gift-card/export-codes', {
        method: 'GET',
        query: { batch_id: batchId },
      });
      downloadTextFile(`gift_cards_${batchId}.txt`, txt, 'text/plain;charset=utf-8;');
    } catch (err) {
      toast.error(err instanceof ApiRequestError ? err.message : '导出失败');
    }
  };

  const couponColumns = useMemo<ColumnDef<Schemas['AdminCouponDto']>[]>(
    () => [
      {
        accessorKey: 'code',
        header: '优惠码',
        cell: ({ row }) => (
          <span className="font-mono text-xs font-semibold text-foreground">
            {row.original.code}
          </span>
        ),
      },
      {
        accessorKey: 'name',
        header: '活动名称',
      },
      {
        id: 'discount',
        header: '优惠力度',
        cell: ({ row }) => (
          <span className="rounded bg-brand-soft px-2 py-0.5 text-xs font-semibold text-brand">
            {row.original.type === 1
              ? `立减 ${formatCents(row.original.value)}`
              : `${row.original.value}% 折扣`}
          </span>
        ),
      },
      {
        id: 'validity',
        header: '有效期',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">
            {formatDate(row.original.started_at)} ~ {formatDate(row.original.ended_at)}
          </span>
        ),
      },
      {
        accessorKey: 'show',
        header: '启用',
        cell: ({ row }) => (
          <Switch
            checked={row.original.show}
            onCheckedChange={() => toggleCouponMutation.mutate(row.original.id)}
          />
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
              onClick={() => openCouponModal(row.original)}
            >
              <Edit3 className="h-3.5 w-3.5" />
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => dropCouponMutation.mutate(row.original.id)}
            >
              <Trash2 className="h-3.5 w-3.5 text-danger" />
            </Button>
          </div>
        ),
      },
    ],
    [dropCouponMutation, toggleCouponMutation],
  );

  const codeColumns = useMemo<ColumnDef<Schemas['GiftCardCodeDto']>[]>(
    () => [
      {
        accessorKey: 'code',
        header: '兑换码',
        cell: ({ row }) => <span className="font-mono text-xs font-semibold">{row.original.code}</span>,
      },
      {
        accessorKey: 'template_name',
        header: '关联模板',
      },
      {
        accessorKey: 'status_name',
        header: '核销状态',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">
            {row.original.status_name} ({row.original.usage_count}/{row.original.max_usage})
          </span>
        ),
      },
      {
        accessorKey: 'batch_id',
        header: '批次号',
        cell: ({ row }) =>
          row.original.batch_id ? (
            <button
              type="button"
              onClick={() => void handleExportBatchTxt(row.original.batch_id ?? '')}
              className="inline-flex items-center gap-1 font-mono text-xs text-brand hover:underline cursor-pointer"
            >
              <Download className="h-3 w-3" />
              <span>{row.original.batch_id}</span>
            </button>
          ) : (
            <span className="text-xs text-muted">—</span>
          ),
      },
      {
        accessorKey: 'created_at',
        header: '生成时间',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">{formatDateTime(row.original.created_at)}</span>
        ),
      },
      {
        id: 'actions',
        header: '操作',
        cell: ({ row }) => (
          <Button
            type="button"
            variant="ghost"
            size="icon"
            onClick={() => deleteCodeMutation.mutate(row.original.id)}
          >
            <Trash2 className="h-3.5 w-3.5 text-danger" />
          </Button>
        ),
      },
    ],
    [deleteCodeMutation],
  );

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-semibold text-foreground">营销优惠券与礼品卡中心</h1>
        <p className="text-xs text-secondary">
          支持固定金额/百分比折扣码批量发卡，以及余额/套餐/流量多类型礼品卡批次制卡导出。
        </p>
      </div>

      <Tabs defaultValue="coupons" className="space-y-5">
        <TabsList>
          <TabsTrigger value="coupons">优惠券管理</TabsTrigger>
          <TabsTrigger value="giftcards">礼品卡与兑换码</TabsTrigger>
        </TabsList>

        {/* Coupons Tab */}
        <TabsContent value="coupons" className="space-y-4">
          <div className="flex justify-end">
            <Button type="button" onClick={() => openCouponModal(null)}>
              <Plus className="h-4 w-4" />
              <span>新建 / 批量生成优惠券</span>
            </Button>
          </div>

          <DataTable
            columns={couponColumns}
            data={couponsQuery.data?.data ?? []}
            isLoading={couponsQuery.isLoading}
            pagination={{
              page: couponPage,
              pageSize: 15,
              total: couponsQuery.data?.total ?? 0,
              onPageChange: setCouponPage,
            }}
          />
        </TabsContent>

        {/* Gift Cards Tab */}
        <TabsContent value="giftcards" className="space-y-5">
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
            <div className="rounded-xl border border-border bg-surface p-4">
              <span className="text-xs text-secondary">礼品卡模板总数</span>
              <p className="mt-1 text-xl font-semibold tabular-nums">
                {giftStatsQuery.data?.total_stats.templates_count ?? 0}
              </p>
            </div>
            <div className="rounded-xl border border-border bg-surface p-4">
              <span className="text-xs text-secondary">启用中模板</span>
              <p className="mt-1 text-xl font-semibold tabular-nums">
                {giftStatsQuery.data?.total_stats.active_templates_count ?? 0}
              </p>
            </div>
            <div className="rounded-xl border border-border bg-surface p-4">
              <span className="text-xs text-secondary">已发卡总量</span>
              <p className="mt-1 text-xl font-semibold tabular-nums">
                {giftStatsQuery.data?.total_stats.codes_count ?? 0}
              </p>
            </div>
            <div className="rounded-xl border border-border bg-surface p-4">
              <span className="text-xs text-secondary">累计核销次数</span>
              <p className="mt-1 text-xl font-semibold text-brand tabular-nums">
                {giftStatsQuery.data?.total_stats.usages_count ?? 0}
              </p>
            </div>
          </div>

          {/* Templates Strip */}
          <div className="rounded-xl border border-border bg-surface p-5 space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-sm font-semibold text-foreground">礼品卡权益模板</h2>
              <div className="flex items-center gap-2">
                <Button type="button" variant="outline" size="sm" onClick={() => setTplOpen(true)}>
                  <Plus className="h-3.5 w-3.5" />
                  <span>创建模板</span>
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={(templatesQuery.data?.data ?? []).length === 0}
                  onClick={() => {
                    const firstId = templatesQuery.data?.data[0]?.id;
                    if (firstId) setGenTplId(String(firstId));
                    setGenCodeOpen(true);
                  }}
                >
                  批量制卡生成兑换码
                </Button>
              </div>
            </div>

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
              {(templatesQuery.data?.data ?? []).map((tpl) => (
                <div
                  key={tpl.id}
                  className="flex items-center justify-between rounded-lg border border-border bg-subtle/25 p-3.5 text-sm"
                >
                  <div>
                    <div className="font-medium text-foreground">{tpl.name}</div>
                    <div className="mt-0.5 text-xs text-secondary tabular-nums">
                      {tpl.type_name} · 已用 {tpl.used_count} / 共 {tpl.codes_count} 张
                    </div>
                  </div>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    onClick={() => deleteTplMutation.mutate(tpl.id)}
                  >
                    <Trash2 className="h-3.5 w-3.5 text-danger" />
                  </Button>
                </div>
              ))}
            </div>
          </div>

          {/* Codes Table */}
          <DataTable
            columns={codeColumns}
            data={codesQuery.data?.data ?? []}
            isLoading={codesQuery.isLoading}
            pagination={{
              page: codesPage,
              pageSize: 15,
              total: codesQuery.data?.total ?? 0,
              onPageChange: setCodesPage,
            }}
          />
        </TabsContent>
      </Tabs>

      {/* Coupon Modal */}
      <Dialog open={couponOpen} onOpenChange={setCouponOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>{editingCoupon ? '编辑优惠券' : '创建 / 批量生成优惠券'}</DialogTitle>
            <DialogDescription>当生成数量大于 1 时，将自动导出 CSV 兑换码文件。</DialogDescription>
          </DialogHeader>

          <form onSubmit={(e) => void handleSaveCoupon(e)} className="space-y-4">
            <div className="space-y-1.5">
              <Label>活动名称</Label>
              <Input required value={cName} onChange={(e) => setCName(e.target.value)} />
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>自定义券码 (留空随机)</Label>
                <Input
                  className="font-mono"
                  value={cCode}
                  onChange={(e) => setCCode(e.target.value)}
                />
              </div>
              {!editingCoupon && (
                <div className="space-y-1.5">
                  <Label>生成张数</Label>
                  <Input
                    type="number"
                    min={1}
                    max={500}
                    value={cGenerateCount}
                    onChange={(e) => setCGenerateCount(e.target.value)}
                  />
                </div>
              )}
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>优惠类型</Label>
                <Select
                  value={cType}
                  onChange={(e) => setCType(e.target.value as '1' | '2')}
                >
                  <option value="1">定额立减 (元)</option>
                  <option value="2">比例折扣 (%)</option>
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label>{cType === '1' ? '减免金额 (元)' : '折扣百分比 (1-100)'}</Label>
                <Input
                  required
                  value={cValueInput}
                  onChange={(e) => setCValueInput(e.target.value)}
                />
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>生效日期</Label>
                <Input
                  type="date"
                  required
                  value={cStartDate}
                  onChange={(e) => setCStartDate(e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>截止日期</Label>
                <Input
                  type="date"
                  required
                  value={cEndDate}
                  onChange={(e) => setCEndDate(e.target.value)}
                />
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>总核销次数上限 (选填)</Label>
                <Input
                  type="number"
                  value={cLimitUse}
                  onChange={(e) => setCLimitUse(e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>单用户限用次数 (选填)</Label>
                <Input
                  type="number"
                  value={cLimitPerUser}
                  onChange={(e) => setCLimitPerUser(e.target.value)}
                />
              </div>
            </div>

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setCouponOpen(false)}>
                取消
              </Button>
              <Button type="submit">确认保存</Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      {/* Create Gift Card Template Modal */}
      <Dialog open={tplOpen} onOpenChange={setTplOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>创建礼品卡模板</DialogTitle>
            <DialogDescription>定义核销该模板兑换码后发放的账户权益。</DialogDescription>
          </DialogHeader>

          <div className="space-y-4">
            <div className="space-y-1.5">
              <Label>模板名称</Label>
              <Input
                placeholder="¥50 储值礼品卡"
                value={tplName}
                onChange={(e) => setTplName(e.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <Label>礼品卡类型</Label>
              <Select value={tplType} onChange={(e) => setTplType(e.target.value)}>
                <option value="1">余额充值卡</option>
                <option value="2">订阅套餐体验卡</option>
                <option value="3">流量加油包</option>
                <option value="4">当期流量清零卡</option>
              </Select>
            </div>

            {tplType === '1' && (
              <div className="space-y-1.5">
                <Label>赠送账户余额 (元)</Label>
                <Input
                  value={tplBalanceYuan}
                  onChange={(e) => setTplBalanceYuan(e.target.value)}
                />
              </div>
            )}

            {tplType === '2' && (
              <div className="grid grid-cols-2 gap-3">
                <div className="space-y-1.5">
                  <Label>赠送套餐</Label>
                  <Select value={tplPlanId} onChange={(e) => setTplPlanId(e.target.value)}>
                    <option value="">选择套餐</option>
                    {(plansQuery.data ?? []).map((p) => (
                      <option key={p.id} value={String(p.id)}>
                        {p.name}
                      </option>
                    ))}
                  </Select>
                </div>
                <div className="space-y-1.5">
                  <Label>有效天数</Label>
                  <Input
                    type="number"
                    value={tplExpireDays}
                    onChange={(e) => setTplExpireDays(e.target.value)}
                  />
                </div>
              </div>
            )}

            {tplType === '3' && (
              <div className="space-y-1.5">
                <Label>增加流量配额 (GB)</Label>
                <Input
                  type="number"
                  value={tplTrafficGb}
                  onChange={(e) => setTplTrafficGb(e.target.value)}
                />
              </div>
            )}

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setTplOpen(false)}>
                取消
              </Button>
              <Button
                type="button"
                disabled={!tplName.trim() || createTplMutation.isPending}
                onClick={() => createTplMutation.mutate()}
              >
                保存模板
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>

      {/* Generate Gift Card Codes Modal */}
      <Dialog open={genCodeOpen} onOpenChange={setGenCodeOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>批量生成礼品卡兑换码</DialogTitle>
            <DialogDescription>按批次生成唯一兑换码，支持直接下载 CSV。</DialogDescription>
          </DialogHeader>

          <form onSubmit={(e) => void handleGenerateGiftCodes(e)} className="space-y-4">
            <div className="space-y-1.5">
              <Label>选择模板</Label>
              <Select value={genTplId} onChange={(e) => setGenTplId(e.target.value)}>
                {(templatesQuery.data?.data ?? []).map((t) => (
                  <option key={t.id} value={String(t.id)}>
                    {t.name}
                  </option>
                ))}
              </Select>
            </div>

            <div className="grid grid-cols-3 gap-2">
              <div className="space-y-1.5">
                <Label>数量</Label>
                <Input
                  type="number"
                  min={1}
                  max={1000}
                  value={genCount}
                  onChange={(e) => setGenCount(e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>前缀</Label>
                <Input value={genPrefix} onChange={(e) => setGenPrefix(e.target.value)} />
              </div>
              <div className="space-y-1.5">
                <Label>单码可用次数</Label>
                <Input
                  type="number"
                  min={1}
                  value={genMaxUsage}
                  onChange={(e) => setGenMaxUsage(e.target.value)}
                />
              </div>
            </div>

            <label className="flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch checked={genCsv} onCheckedChange={setGenCsv} />
              <span>生成后立即导出 CSV 文件</span>
            </label>

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setGenCodeOpen(false)}>
                取消
              </Button>
              <Button type="submit">开始制卡</Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}
