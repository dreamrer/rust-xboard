import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ColumnDef, SortingState } from '@tanstack/react-table';
import {
  Ban,
  Download,
  Edit3,
  Filter,
  KeyRound,
  Mail,
  Plus,
  RotateCcw,
  Search,
  Trash2,
  UserPlus,
} from 'lucide-react';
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
import { Input, Select, Textarea } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  bytesToGiBNumber,
  dateInputToUnix,
  formatBytes,
  formatCents,
  formatDate,
  giBToBytes,
  unixToDateInput,
} from '@/lib/format';
import { downloadTextFile } from '@/lib/utils';
import { useToast } from '@/providers/toast';

interface FilterRow {
  field: string;
  value: string;
}

const FILTERABLE_FIELDS = [
  { value: 'email', label: '电子邮箱 (包含)' },
  { value: 'id', label: '用户 ID (精确)' },
  { value: 'plan_id', label: '套餐 ID' },
  { value: 'banned', label: '封禁状态 (1=封禁, 0=正常)' },
  { value: 'is_admin', label: '管理员身份 (1=是, 0=否)' },
  { value: 'uuid', label: '节点 UUID' },
  { value: 'token', label: '订阅 Token' },
  { value: 'invite_user_id', label: '邀请人 ID' },
  { value: 'remarks', label: '管理员备注' },
] as const;

export function UsersPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [page, setPage] = useState(1);
  const [sorting, setSorting] = useState<SortingState>([{ id: 'id', desc: true }]);
  const [quickEmail, setQuickEmail] = useState('');
  const [appliedFilters, setAppliedFilters] = useState<Schemas['FilterItem'][]>([]);

  // Drawers & Modals
  const [filterDrawerOpen, setFilterDrawerOpen] = useState(false);
  const [draftFilters, setDraftFilters] = useState<FilterRow[]>([
    { field: 'email', value: '' },
  ]);

  const [editingUser, setEditingUser] = useState<Schemas['AdminUserDto'] | null>(null);
  const [editEmail, setEditEmail] = useState('');
  const [editPassword, setEditPassword] = useState('');
  const [editBalanceYuan, setEditBalanceYuan] = useState('0');
  const [editCommYuan, setEditCommYuan] = useState('0');
  const [editCommRate, setEditCommRate] = useState('');
  const [editDiscount, setEditDiscount] = useState('');
  const [editQuotaGb, setEditQuotaGb] = useState('0');
  const [editPlanId, setEditPlanId] = useState('');
  const [editExpireDate, setEditExpireDate] = useState('');
  const [editSpeedLimit, setEditSpeedLimit] = useState('');
  const [editDeviceLimit, setEditDeviceLimit] = useState('');
  const [editRemarks, setEditRemarks] = useState('');
  const [editBanned, setEditBanned] = useState(false);
  const [editIsAdmin, setEditIsAdmin] = useState(false);
  const [editIsStaff, setEditIsStaff] = useState(false);

  const [generateOpen, setGenerateOpen] = useState(false);
  const [genPrefix, setGenPrefix] = useState('');
  const [genSuffix, setGenSuffix] = useState('example.com');
  const [genCount, setGenCount] = useState('1');
  const [genPlanId, setGenPlanId] = useState('');
  const [genDownloadCsv, setGenDownloadCsv] = useState(false);

  const [mailOpen, setMailOpen] = useState(false);
  const [mailSubject, setMailSubject] = useState('');
  const [mailBody, setMailBody] = useState('');

  const combinedFilters = useMemo(() => {
    const list = [...appliedFilters];
    if (quickEmail.trim()) {
      list.push({ id: 'email', value: quickEmail.trim() });
    }
    return list;
  }, [appliedFilters, quickEmail]);

  const sortPayload = useMemo<Schemas['SortClause'][]>(
    () => sorting.map((s) => ({ id: s.id, desc: s.desc })),
    [sorting],
  );

  const usersQuery = useQuery({
    queryKey: ['admin', 'users', page, combinedFilters, sortPayload],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/user/fetch', {
          params: { path: adminPathParams() },
          body: {
            current: page,
            page_size: 15,
            filter: combinedFilters,
            sort: sortPayload,
          },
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

  const invalidateUsers = () => {
    void queryClient.invalidateQueries({ queryKey: ['admin', 'users'] });
  };

  const openEditUser = (u: Schemas['AdminUserDto']) => {
    setEditingUser(u);
    setEditEmail(u.email);
    setEditPassword('');
    setEditBalanceYuan((u.balance_cents / 100).toFixed(2));
    setEditCommYuan((u.commission_balance_cents / 100).toFixed(2));
    setEditCommRate(u.commission_rate !== null && u.commission_rate !== undefined ? String(u.commission_rate) : '');
    setEditDiscount(u.discount !== null && u.discount !== undefined ? String(u.discount) : '');
    setEditQuotaGb(String(bytesToGiBNumber(u.transfer_enable)));
    setEditPlanId(u.plan_id ? String(u.plan_id) : '');
    setEditExpireDate(unixToDateInput(u.expired_at));
    setEditSpeedLimit(u.speed_limit ? String(u.speed_limit) : '');
    setEditDeviceLimit(u.device_limit ? String(u.device_limit) : '');
    setEditRemarks(u.remarks ?? '');
    setEditBanned(u.banned);
    setEditIsAdmin(u.is_admin);
    setEditIsStaff(u.is_staff);
  };

  const updateUserMutation = useMutation({
    mutationFn: async () => {
      if (!editingUser) throw new ApiRequestError('No user');
      const gbNum = Number.parseFloat(editQuotaGb);
      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/user/update', {
          params: { path: adminPathParams() },
          body: {
            id: editingUser.id,
            email: editEmail.trim(),
            ...(editPassword.trim() ? { password: editPassword.trim() } : {}),
            balance: editBalanceYuan.trim() || '0',
            commission_balance: editCommYuan.trim() || '0',
            commission_rate: editCommRate.trim() ? Number.parseInt(editCommRate, 10) : null,
            discount: editDiscount.trim() ? Number.parseInt(editDiscount, 10) : null,
            transfer_enable: Number.isFinite(gbNum) ? giBToBytes(gbNum) : 0,
            plan_id: editPlanId ? Number.parseInt(editPlanId, 10) : null,
            expired_at: editExpireDate ? dateInputToUnix(editExpireDate) : null,
            speed_limit: editSpeedLimit.trim() ? Number.parseInt(editSpeedLimit, 10) : null,
            device_limit: editDeviceLimit.trim() ? Number.parseInt(editDeviceLimit, 10) : null,
            remarks: editRemarks.trim() || null,
            banned: editBanned,
            is_admin: editIsAdmin,
            is_staff: editIsStaff,
          },
        }),
      );
    },
    onSuccess: () => {
      setEditingUser(null);
      invalidateUsers();
      toast.success('用户资料与配额已更新');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '更新用户失败');
    },
  });

  const resetTrafficMutation = useMutation({
    mutationFn: async (userId: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/traffic-reset/reset-user', {
          params: { path: adminPathParams() },
          body: { user_id: userId },
        }),
      ),
    onSuccess: () => {
      invalidateUsers();
      toast.success('已手动清零该用户当期已用流量');
    },
  });

  const resetSecretMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/user/resetSecret', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      invalidateUsers();
      toast.success('已重置该用户的 UUID 与订阅 Token');
    },
  });

  const destroyUserMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/user/destroy', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      invalidateUsers();
      toast.success('用户已永久删除');
    },
  });

  const handleExportCsv = async () => {
    try {
      const csv = await fetchAdminAttachment('user/dumpCSV', {
        method: 'POST',
        body: { scope: 'filtered', filter: combinedFilters, sort: sortPayload },
      });
      downloadTextFile('xboard_users.csv', csv);
      toast.success('CSV 已导出');
    } catch (err) {
      toast.error(err instanceof ApiRequestError ? err.message : '导出失败');
    }
  };

  const handleGenerateUsers = async (e: FormEvent) => {
    e.preventDefault();
    const count = Number.parseInt(genCount, 10) || 1;
    try {
      const payload = {
        email_prefix: genPrefix.trim() || null,
        email_suffix: genSuffix.trim(),
        plan_id: genPlanId ? Number.parseInt(genPlanId, 10) : null,
        generate_count: count,
        download_csv: genDownloadCsv,
      };
      if (genDownloadCsv) {
        const csv = await fetchAdminAttachment('user/generate', {
          method: 'POST',
          body: payload,
        });
        downloadTextFile('generated_users.csv', csv);
      } else {
        unwrapEnvelope(
          await apiClient.POST('/api/v2/{secure_path}/user/generate', {
            params: { path: adminPathParams() },
            body: payload,
          }),
        );
      }
      setGenerateOpen(false);
      invalidateUsers();
      toast.success('批量创建用户完成');
    } catch (err) {
      toast.error(err instanceof ApiRequestError ? err.message : '创建用户失败');
    }
  };

  const sendMailMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/user/sendMail', {
          params: { path: adminPathParams() },
          body: {
            subject: mailSubject.trim(),
            content: mailBody.trim(),
            scope: 'filtered',
            filter: combinedFilters,
          },
        }),
      ),
    onSuccess: () => {
      setMailOpen(false);
      setMailSubject('');
      setMailBody('');
      toast.success('群发邮件任务已投递至后台队列');
    },
  });

  const batchBanMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/user/ban', {
          params: { path: adminPathParams() },
          body: {
            scope: 'filtered',
            filter: combinedFilters,
          },
        }),
      ),
    onSuccess: () => {
      invalidateUsers();
      toast.success('已封禁当前筛选条件下的用户');
    },
  });

  const applyAdvancedFilters = () => {
    const valid = draftFilters
      .filter((r) => r.value.trim().length > 0)
      .map((r) => ({ id: r.field, value: r.value.trim() }));
    setAppliedFilters(valid);
    setPage(1);
    setFilterDrawerOpen(false);
  };

  const columns = useMemo<ColumnDef<Schemas['AdminUserDto']>[]>(
    () => [
      {
        accessorKey: 'id',
        header: 'ID',
        cell: ({ row }) => <span className="font-mono text-xs">#{row.original.id}</span>,
      },
      {
        accessorKey: 'email',
        header: '账号邮箱',
        cell: ({ row }) => (
          <div>
            <div className="flex items-center gap-1.5 font-medium text-foreground">
              <span>{row.original.email}</span>
              {row.original.is_admin && (
                <span className="rounded bg-brand-soft px-1.5 py-0.5 text-[10px] font-semibold text-brand">
                  ADMIN
                </span>
              )}
              {row.original.banned && (
                <span className="rounded bg-danger/15 px-1.5 py-0.5 text-[10px] font-semibold text-danger">
                  封禁
                </span>
              )}
            </div>
            {row.original.remarks && (
              <div className="text-xs text-muted truncate max-w-52">{row.original.remarks}</div>
            )}
          </div>
        ),
      },
      {
        id: 'plan',
        header: '所属套餐',
        enableSorting: false,
        cell: ({ row }) => (
          <span className="text-xs text-secondary">{row.original.plan?.name ?? '无有效套餐'}</span>
        ),
      },
      {
        accessorKey: 'total_used',
        header: '已用 / 总配额',
        cell: ({ row }) => (
          <span className="text-xs">
            {formatBytes(row.original.total_used)} / {formatBytes(row.original.transfer_enable)}
          </span>
        ),
      },
      {
        accessorKey: 'balance_cents',
        header: '余额 / 佣金',
        cell: ({ row }) => (
          <span className="text-xs">
            {formatCents(row.original.balance_cents)} /{' '}
            {formatCents(row.original.commission_balance_cents)}
          </span>
        ),
      },
      {
        accessorKey: 'expired_at',
        header: '到期日',
        cell: ({ row }) => (
          <span className="text-xs text-secondary">
            {row.original.expired_at ? formatDate(row.original.expired_at) : '长期有效'}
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
              variant="ghost"
              size="icon"
              onClick={() => openEditUser(row.original)}
              title="编辑详情与配额"
            >
              <Edit3 className="h-3.5 w-3.5" />
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => resetTrafficMutation.mutate(row.original.id)}
              title="清零已用流量"
            >
              <RotateCcw className="h-3.5 w-3.5" />
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => resetSecretMutation.mutate(row.original.id)}
              title="重置订阅密钥与 UUID"
            >
              <KeyRound className="h-3.5 w-3.5" />
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              onClick={() => destroyUserMutation.mutate(row.original.id)}
              title="删除用户"
            >
              <Trash2 className="h-3.5 w-3.5 text-danger" />
            </Button>
          </div>
        ),
      },
    ],
    [destroyUserMutation, resetSecretMutation, resetTrafficMutation],
  );

  return (
    <div className="space-y-5">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-semibold text-foreground">用户管理</h1>
          <p className="text-xs text-secondary">
            支持多条件组合高级筛选、余额与流量配额精确调整、批量开户导出及邮件推送。
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" variant="outline" size="sm" onClick={() => setMailOpen(true)}>
            <Mail className="h-3.5 w-3.5" />
            <span>群发邮件</span>
          </Button>
          <Button type="button" variant="outline" size="sm" onClick={() => void handleExportCsv()}>
            <Download className="h-3.5 w-3.5" />
            <span>导出 CSV</span>
          </Button>
          {appliedFilters.length > 0 && (
            <Button
              type="button"
              variant="danger"
              size="sm"
              onClick={() => batchBanMutation.mutate()}
            >
              <Ban className="h-3.5 w-3.5" />
              <span>封禁筛选结果</span>
            </Button>
          )}
          <Button type="button" size="sm" onClick={() => setGenerateOpen(true)}>
            <UserPlus className="h-3.5 w-3.5" />
            <span>生成账号</span>
          </Button>
        </div>
      </div>

      {/* Search & Filter Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="relative w-full sm:w-72">
          <Search className="pointer-events-none absolute top-1/2 left-3 h-4 w-4 -translate-y-1/2 text-muted" />
          <Input
            placeholder="快速按邮箱检索..."
            value={quickEmail}
            onChange={(e) => {
              setQuickEmail(e.target.value);
              setPage(1);
            }}
            className="pl-9"
          />
        </div>

        <div className="flex items-center gap-2">
          {appliedFilters.length > 0 && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => setAppliedFilters([])}
            >
              清空 {appliedFilters.length} 项筛选
            </Button>
          )}
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => setFilterDrawerOpen(true)}
          >
            <Filter className="h-3.5 w-3.5" />
            <span>高级筛选抽屉</span>
          </Button>
        </div>
      </div>

      <DataTable
        columns={columns}
        data={usersQuery.data?.data ?? []}
        isLoading={usersQuery.isLoading}
        sorting={sorting}
        onSortingChange={setSorting}
        manualSorting
        pagination={{
          page,
          pageSize: 15,
          total: usersQuery.data?.total ?? 0,
          onPageChange: setPage,
        }}
      />

      {/* Advanced Filter Drawer */}
      <Dialog open={filterDrawerOpen} onOpenChange={setFilterDrawerOpen}>
        <DrawerContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>用户高级多条件筛选</DialogTitle>
            <DialogDescription>组合多个属性条件精准筛选目标用户群，支持直接导出或群发通知。</DialogDescription>
          </DialogHeader>

          <div className="mt-5 space-y-3">
            {draftFilters.map((row, idx) => (
              <div key={idx} className="flex items-center gap-2">
                <Select
                  className="w-48 shrink-0"
                  value={row.field}
                  onChange={(e) =>
                    setDraftFilters((prev) =>
                      prev.map((item, i) =>
                        i === idx ? { ...item, field: e.target.value } : item,
                      ),
                    )
                  }
                >
                  {FILTERABLE_FIELDS.map((f) => (
                    <option key={f.value} value={f.value}>
                      {f.label}
                    </option>
                  ))}
                </Select>
                <Input
                  placeholder="输入匹配值..."
                  value={row.value}
                  onChange={(e) =>
                    setDraftFilters((prev) =>
                      prev.map((item, i) =>
                        i === idx ? { ...item, value: e.target.value } : item,
                      ),
                    )
                  }
                />
                {draftFilters.length > 1 && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    onClick={() =>
                      setDraftFilters((prev) => prev.filter((_, i) => i !== idx))
                    }
                  >
                    <Trash2 className="h-4 w-4 text-danger" />
                  </Button>
                )}
              </div>
            ))}

            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() =>
                setDraftFilters((prev) => [...prev, { field: 'plan_id', value: '' }])
              }
            >
              <Plus className="h-3.5 w-3.5" />
              <span>增加筛选条件</span>
            </Button>

            <div className="flex justify-end gap-2 border-t border-border pt-4">
              <Button
                type="button"
                variant="outline"
                onClick={() => {
                  setDraftFilters([{ field: 'email', value: '' }]);
                  setAppliedFilters([]);
                  setFilterDrawerOpen(false);
                }}
              >
                重置全部
              </Button>
              <Button type="button" onClick={applyAdvancedFilters}>
                应用筛选
              </Button>
            </div>
          </div>
        </DrawerContent>
      </Dialog>

      {/* Edit User Drawer */}
      <Dialog
        open={editingUser !== null}
        onOpenChange={(open) => {
          if (!open) setEditingUser(null);
        }}
      >
        <DrawerContent className="max-w-xl">
          {editingUser && (
            <>
              <DialogHeader>
                <DialogTitle>编辑用户 #{editingUser.id}</DialogTitle>
                <DialogDescription className="font-mono text-xs">
                  UUID: {editingUser.uuid}
                </DialogDescription>
              </DialogHeader>

              <div className="mt-5 space-y-4 pb-6">
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label>电子邮箱</Label>
                    <Input value={editEmail} onChange={(e) => setEditEmail(e.target.value)} />
                  </div>
                  <div className="space-y-1.5">
                    <Label>重置登录密码 (留空不修改)</Label>
                    <Input
                      type="password"
                      placeholder="输入新密码以覆盖"
                      value={editPassword}
                      onChange={(e) => setEditPassword(e.target.value)}
                    />
                  </div>

                  <div className="space-y-1.5">
                    <Label>当前订阅套餐</Label>
                    <Select value={editPlanId} onChange={(e) => setEditPlanId(e.target.value)}>
                      <option value="">无套餐</option>
                      {(plansQuery.data ?? []).map((p) => (
                        <option key={p.id} value={String(p.id)}>
                          {p.name}
                        </option>
                      ))}
                    </Select>
                  </div>

                  <div className="space-y-1.5">
                    <Label>到期日期 (留空为长期有效)</Label>
                    <Input
                      type="date"
                      value={editExpireDate}
                      onChange={(e) => setEditExpireDate(e.target.value)}
                    />
                  </div>

                  <div className="space-y-1.5">
                    <Label>总可用流量配额 (GB)</Label>
                    <Input
                      type="number"
                      step="0.01"
                      className="tabular-nums"
                      value={editQuotaGb}
                      onChange={(e) => setEditQuotaGb(e.target.value)}
                    />
                  </div>

                  <div className="grid grid-cols-2 gap-2">
                    <div className="space-y-1.5">
                      <Label>账户余额 (元)</Label>
                      <Input
                        inputMode="decimal"
                        className="tabular-nums"
                        value={editBalanceYuan}
                        onChange={(e) => setEditBalanceYuan(e.target.value)}
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>佣金余额 (元)</Label>
                      <Input
                        inputMode="decimal"
                        className="tabular-nums"
                        value={editCommYuan}
                        onChange={(e) => setEditCommYuan(e.target.value)}
                      />
                    </div>
                  </div>

                  <div className="grid grid-cols-2 gap-2">
                    <div className="space-y-1.5">
                      <Label>专属返佣比例 (%)</Label>
                      <Input
                        type="number"
                        placeholder="默认"
                        value={editCommRate}
                        onChange={(e) => setEditCommRate(e.target.value)}
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>专属购卡折扣 (%)</Label>
                      <Input
                        type="number"
                        placeholder="无折扣"
                        value={editDiscount}
                        onChange={(e) => setEditDiscount(e.target.value)}
                      />
                    </div>
                  </div>

                  <div className="grid grid-cols-2 gap-2">
                    <div className="space-y-1.5">
                      <Label>单用户限速 (Mbps)</Label>
                      <Input
                        type="number"
                        value={editSpeedLimit}
                        onChange={(e) => setEditSpeedLimit(e.target.value)}
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>在线设备上限</Label>
                      <Input
                        type="number"
                        value={editDeviceLimit}
                        onChange={(e) => setEditDeviceLimit(e.target.value)}
                      />
                    </div>
                  </div>

                  <div className="space-y-1.5 sm:col-span-2">
                    <Label>管理员内部备注</Label>
                    <Textarea
                      rows={2}
                      value={editRemarks}
                      onChange={(e) => setEditRemarks(e.target.value)}
                    />
                  </div>
                </div>

                <div className="flex flex-wrap gap-6 border-t border-border pt-4">
                  <label className="inline-flex items-center gap-2 text-xs font-medium text-danger cursor-pointer">
                    <Switch checked={editBanned} onCheckedChange={setEditBanned} />
                    <span>封禁该账户</span>
                  </label>
                  <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
                    <Switch checked={editIsAdmin} onCheckedChange={setEditIsAdmin} />
                    <span>授予管理员权限</span>
                  </label>
                  <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
                    <Switch checked={editIsStaff} onCheckedChange={setEditIsStaff} />
                    <span>客服人员身份</span>
                  </label>
                </div>

                <div className="flex justify-end gap-2 border-t border-border pt-4">
                  <Button type="button" variant="outline" onClick={() => setEditingUser(null)}>
                    取消
                  </Button>
                  <Button
                    type="button"
                    disabled={updateUserMutation.isPending}
                    onClick={() => updateUserMutation.mutate()}
                  >
                    保存用户修改
                  </Button>
                </div>
              </div>
            </>
          )}
        </DrawerContent>
      </Dialog>

      {/* Batch Generate Users Modal */}
      <Dialog open={generateOpen} onOpenChange={setGenerateOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>批量生成用户账号</DialogTitle>
            <DialogDescription>支持指定前缀或随机生成批量测试/渠道分发账号。</DialogDescription>
          </DialogHeader>

          <form onSubmit={(e) => void handleGenerateUsers(e)} className="space-y-4">
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>邮箱前缀 (留空随机)</Label>
                <Input value={genPrefix} onChange={(e) => setGenPrefix(e.target.value)} />
              </div>
              <div className="space-y-1.5">
                <Label>邮箱域名后缀</Label>
                <Input required value={genSuffix} onChange={(e) => setGenSuffix(e.target.value)} />
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>生成数量</Label>
                <Input
                  type="number"
                  min={1}
                  max={500}
                  value={genCount}
                  onChange={(e) => setGenCount(e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>初始绑定套餐</Label>
                <Select value={genPlanId} onChange={(e) => setGenPlanId(e.target.value)}>
                  <option value="">无套餐</option>
                  {(plansQuery.data ?? []).map((p) => (
                    <option key={p.id} value={String(p.id)}>
                      {p.name}
                    </option>
                  ))}
                </Select>
              </div>
            </div>

            <label className="flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch checked={genDownloadCsv} onCheckedChange={setGenDownloadCsv} />
              <span>生成后立即下载账号密码 CSV 清单</span>
            </label>

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setGenerateOpen(false)}>
                取消
              </Button>
              <Button type="submit">立即生成</Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      {/* Mass Send Mail Modal */}
      <Dialog open={mailOpen} onOpenChange={setMailOpen}>
        <DialogContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>向筛选用户群发邮件</DialogTitle>
            <DialogDescription>
              将投递给当前筛选条件匹配的共 {usersQuery.data?.total ?? 0} 位用户。
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-4">
            <div className="space-y-1.5">
              <Label>邮件标题</Label>
              <Input value={mailSubject} onChange={(e) => setMailSubject(e.target.value)} />
            </div>
            <div className="space-y-1.5">
              <Label>邮件内容</Label>
              <Textarea rows={5} value={mailBody} onChange={(e) => setMailBody(e.target.value)} />
            </div>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setMailOpen(false)}>
                取消
              </Button>
              <Button
                type="button"
                disabled={!mailSubject.trim() || !mailBody.trim() || sendMailMutation.isPending}
                onClick={() => sendMailMutation.mutate()}
              >
                提交发送队列
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}
