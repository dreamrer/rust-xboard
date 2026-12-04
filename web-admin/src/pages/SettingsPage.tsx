import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Database, Mail, RotateCcw, Save, Send } from 'lucide-react';
import { useEffect, useState } from 'react';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  setSecurePath,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { Switch, Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/controls';
import { Input, Select, Textarea } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { useToast } from '@/providers/toast';

type ConfigRecord = Record<string, unknown>;

function readSection(root: unknown, key: string): ConfigRecord {
  if (typeof root !== 'object' || root === null) return {};
  const sec = (root as ConfigRecord)[key];
  return typeof sec === 'object' && sec !== null && !Array.isArray(sec)
    ? (sec as ConfigRecord)
    : {};
}

function asStr(val: unknown, fallback = ''): string {
  if (typeof val === 'string') return val;
  if (typeof val === 'number') return String(val);
  return fallback;
}

function asBool(val: unknown, fallback = false): boolean {
  if (typeof val === 'boolean') return val;
  if (val === 1 || val === '1' || val === 'true') return true;
  if (val === 0 || val === '0' || val === 'false') return false;
  return fallback;
}

function asArrayStr(val: unknown): string {
  if (Array.isArray(val)) return val.map(String).join(', ');
  if (typeof val === 'string') return val;
  return '';
}

export function SettingsPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [formState, setFormState] = useState<Record<string, unknown>>({});
  const [selectedMailTpl, setSelectedMailTpl] = useState<string>('verify');
  const [mailSubject, setMailSubject] = useState('');
  const [mailContent, setMailContent] = useState('');

  const configQuery = useQuery({
    queryKey: ['admin', 'config'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/config/fetch', {
          params: { path: adminPathParams() },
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

  const mailTemplatesQuery = useQuery({
    queryKey: ['admin', 'mail-templates'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/mail/template/list', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  const mailTemplateDetailQuery = useQuery({
    queryKey: ['admin', 'mail-template', selectedMailTpl],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/mail/template/get', {
          params: { path: adminPathParams(), query: { name: selectedMailTpl } },
        }),
      ),
    enabled: Boolean(selectedMailTpl),
  });

  useEffect(() => {
    if (!configQuery.data) return;
    const merged: Record<string, unknown> = {};
    for (const secKey of [
      'site',
      'safe',
      'email',
      'subscribe',
      'subscribe_template',
      'server',
      'invite',
      'telegram',
    ]) {
      Object.assign(merged, readSection(configQuery.data, secKey));
    }
    merged.email_whitelist_suffix_text = asArrayStr(merged.email_whitelist_suffix);
    merged.commission_withdraw_method_text = asArrayStr(merged.commission_withdraw_method);
    setFormState(merged);
  }, [configQuery.data]);

  useEffect(() => {
    if (mailTemplateDetailQuery.data) {
      setMailSubject(mailTemplateDetailQuery.data.subject);
      setMailContent(mailTemplateDetailQuery.data.content);
    }
  }, [mailTemplateDetailQuery.data]);

  const setField = (key: string, value: unknown) => {
    setFormState((prev) => ({ ...prev, [key]: value }));
  };

  const saveConfigMutation = useMutation({
    mutationFn: async (keys: string[]) => {
      const payload: Record<string, unknown> = {};
      for (const k of keys) {
        if (k === 'email_whitelist_suffix') {
          payload[k] = asStr(formState.email_whitelist_suffix_text)
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean);
        } else if (k === 'commission_withdraw_method') {
          payload[k] = asStr(formState.commission_withdraw_method_text)
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean);
        } else {
          payload[k] = formState[k] ?? null;
        }
      }
      const ok = unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/config/save', {
          params: { path: adminPathParams() },
          body: payload,
        }),
      );
      if (keys.includes('secure_path') && typeof formState.secure_path === 'string') {
        setSecurePath(formState.secure_path);
      }
      return ok;
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'config'] });
      toast.success('系统配置已保存并热更新');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '保存配置失败');
    },
  });

  const testMailMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/config/testSendMail', {
          params: { path: adminPathParams() },
        }),
      ),
    onSuccess: () => toast.success('测试邮件已发送至当前管理员邮箱'),
    onError: (err) => toast.error(err instanceof ApiRequestError ? err.message : '发送测试邮件失败'),
  });

  const webhookMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/config/setTelegramWebhook', {
          params: { path: adminPathParams() },
          body: {
            telegram_bot_token: asStr(formState.telegram_bot_token) || null,
          },
        }),
      ),
    onSuccess: () => toast.success('Telegram Bot Webhook 已成功注册'),
    onError: (err) => toast.error(err instanceof ApiRequestError ? err.message : 'Webhook 设置失败'),
  });

  const saveMailTplMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/mail/template/save', {
          params: { path: adminPathParams() },
          body: {
            name: selectedMailTpl,
            subject: mailSubject,
            content: mailContent,
          },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'mail-templates'] });
      void queryClient.invalidateQueries({ queryKey: ['admin', 'mail-template', selectedMailTpl] });
      toast.success('邮件模板已保存');
    },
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

  const toggleRedisCacheMutation = useMutation({
    mutationFn: async (payload: { enabled: boolean; cluster?: boolean }) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/system/redisCache', {
          params: { path: adminPathParams() },
          body: payload,
        }),
      ),
    onSuccess: (status) => {
      queryClient.setQueryData(['admin', 'redis-cache'], status);
      void queryClient.invalidateQueries({ queryKey: ['admin', 'config'] });
      toast.success(status.message);
    },
    onError: (err) => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'redis-cache'] });
      toast.error(
        err instanceof ApiRequestError ? err.message : 'Redis 连接测试失败，已继续使用 PostgreSQL',
      );
    },
  });

  const resetMailTplMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/mail/template/reset', {
          params: { path: adminPathParams() },
          body: { name: selectedMailTpl },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'mail-template', selectedMailTpl] });
      toast.success('已恢复为默认邮件模板');
    },
  });

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-semibold text-foreground">系统全局设置</h1>
        <p className="text-xs text-secondary">
          默认仅依赖 PostgreSQL 与进程内缓存；节点或用户增长后可随时开启下方 Redis 缓存开关，无需重启进程。
        </p>
      </div>

      {/* Optional Redis Cache Live Toggle */}
      <div className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-border bg-surface px-5 py-4">
        <div className="flex items-start gap-3">
          <div className="mt-0.5 rounded-lg bg-brand-soft p-2 text-brand">
            <Database className="h-4 w-4" />
          </div>
          <div className="space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-semibold text-foreground">启用 Redis 缓存</span>
              <span
                className={
                  redisCacheQuery.data?.state === 'active'
                    ? 'inline-flex items-center rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-xs font-medium text-emerald-600 dark:text-emerald-400'
                    : redisCacheQuery.data?.state === 'fallback'
                      ? 'inline-flex items-center rounded-full bg-amber-500/15 px-2.5 py-0.5 text-xs font-medium text-amber-600 dark:text-amber-400'
                      : 'inline-flex items-center rounded-full bg-muted px-2.5 py-0.5 text-xs font-medium text-secondary'
                }
              >
                {toggleRedisCacheMutation.isPending
                  ? '正在测试 Redis 连接...'
                  : (redisCacheQuery.data?.message ?? '加载状态中...')}
              </span>
            </div>
            <p className="text-xs text-secondary">
              {redisCacheQuery.data?.state === 'fallback' && redisCacheQuery.data.last_error
                ? `最近错误：${redisCacheQuery.data.last_error}`
                : `开启前将自动测试部署环境变量 ${redisCacheQuery.data?.cluster ? 'REDIS_NODES' : 'REDIS_URL'}；若 Redis 临时断开将自动回退 PostgreSQL，恢复后自动重连。`}
            </p>
          </div>
        </div>
        <Switch
          checked={Boolean(redisCacheQuery.data?.enabled)}
          disabled={toggleRedisCacheMutation.isPending || redisCacheQuery.isLoading}
          onCheckedChange={(checked) => toggleRedisCacheMutation.mutate({ enabled: checked })}
        />
      </div>

      {/* Standalone vs Redis Cluster live switch */}
      <div className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-border bg-surface px-5 py-4">
        <div className="flex items-start gap-3">
          <div className="mt-0.5 rounded-lg bg-brand-soft p-2 text-brand">
            <Database className="h-4 w-4" />
          </div>
          <div className="space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-semibold text-foreground">使用 Redis Cluster</span>
              <span className="inline-flex items-center rounded-full bg-muted px-2.5 py-0.5 text-xs font-medium text-secondary">
                {redisCacheQuery.data?.cluster ? 'Cluster 模式' : '单节点模式'}
              </span>
            </div>
            <p className="text-xs text-secondary">
              {redisCacheQuery.data?.cluster_configured
                ? '使用 REDIS_NODES 中的集群节点（仅支持 DB 0）；缓存已启用时切换会自动测试连接，失败则回退原模式。'
                : '未配置 REDIS_NODES，请在部署环境变量中配置逗号分隔的集群节点后再开启。'}
            </p>
          </div>
        </div>
        <Switch
          checked={Boolean(redisCacheQuery.data?.cluster)}
          disabled={
            toggleRedisCacheMutation.isPending ||
            redisCacheQuery.isLoading ||
            !redisCacheQuery.data?.cluster_configured
          }
          onCheckedChange={(checked) =>
            toggleRedisCacheMutation.mutate({
              enabled: Boolean(redisCacheQuery.data?.enabled),
              cluster: checked,
            })
          }
        />
      </div>

      <Tabs defaultValue="site" className="space-y-5">
        <TabsList>
          <TabsTrigger value="site">站点基础</TabsTrigger>
          <TabsTrigger value="safe">安全与人机验证</TabsTrigger>
          <TabsTrigger value="email">邮件服务与模板</TabsTrigger>
          <TabsTrigger value="subscribe">订阅与规则模板</TabsTrigger>
          <TabsTrigger value="server">节点通信</TabsTrigger>
          <TabsTrigger value="invite">邀请返佣</TabsTrigger>
          <TabsTrigger value="telegram">Telegram 通知</TabsTrigger>
        </TabsList>

        {/* 1. Site */}
        <TabsContent value="site" className="rounded-xl border border-border bg-surface p-6 space-y-5">
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label>站点名称 (app_name)</Label>
              <Input
                value={asStr(formState.app_name)}
                onChange={(e) => setField('app_name', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>站点主域名 URL (app_url)</Label>
              <Input
                placeholder="https://panel.example.com"
                value={asStr(formState.app_url)}
                onChange={(e) => setField('app_url', e.target.value)}
              />
            </div>
            <div className="space-y-1.5 sm:col-span-2">
              <Label>站点描述 (app_description)</Label>
              <Input
                value={asStr(formState.app_description)}
                onChange={(e) => setField('app_description', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>独立订阅域名 URL (subscribe_url，选填)</Label>
              <Input
                placeholder="https://sub.example.com"
                value={asStr(formState.subscribe_url)}
                onChange={(e) => setField('subscribe_url', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>服务条款链接 (tos_url)</Label>
              <Input
                value={asStr(formState.tos_url)}
                onChange={(e) => setField('tos_url', e.target.value)}
              />
            </div>
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>货币代码</Label>
                <Input
                  value={asStr(formState.currency, 'CNY')}
                  onChange={(e) => setField('currency', e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>货币符号</Label>
                <Input
                  value={asStr(formState.currency_symbol, '¥')}
                  onChange={(e) => setField('currency_symbol', e.target.value)}
                />
              </div>
            </div>
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>新用户注册赠送套餐</Label>
                <Select
                  value={asStr(formState.try_out_plan_id, '0')}
                  onChange={(e) => setField('try_out_plan_id', Number(e.target.value))}
                >
                  <option value="0">不赠送试用套餐</option>
                  {(plansQuery.data ?? []).map((p) => (
                    <option key={p.id} value={String(p.id)}>
                      {p.name}
                    </option>
                  ))}
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label>试用有效时长 (小时)</Label>
                <Input
                  type="number"
                  value={asStr(formState.try_out_hour, '1')}
                  onChange={(e) => setField('try_out_hour', Number(e.target.value))}
                />
              </div>
            </div>
          </div>

          <div className="flex flex-wrap gap-6 border-t border-border pt-4">
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.stop_register)}
                onCheckedChange={(v) => setField('stop_register', v ? 1 : 0)}
              />
              <span>暂停新用户注册</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.force_https)}
                onCheckedChange={(v) => setField('force_https', v ? 1 : 0)}
              />
              <span>强制 HTTPS 协议链接</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.ticket_must_wait_reply)}
                onCheckedChange={(v) => setField('ticket_must_wait_reply', v)}
              />
              <span>工单需等待管理员回复后方可追问</span>
            </label>
          </div>

          <div className="flex justify-end">
            <Button
              type="button"
              disabled={saveConfigMutation.isPending}
              onClick={() =>
                saveConfigMutation.mutate([
                  'app_name',
                  'app_url',
                  'app_description',
                  'subscribe_url',
                  'tos_url',
                  'currency',
                  'currency_symbol',
                  'try_out_plan_id',
                  'try_out_hour',
                  'stop_register',
                  'force_https',
                  'ticket_must_wait_reply',
                ])
              }
            >
              <Save className="h-4 w-4" />
              <span>保存站点配置</span>
            </Button>
          </div>
        </TabsContent>

        {/* 2. Security & Captcha */}
        <TabsContent value="safe" className="rounded-xl border border-border bg-surface p-6 space-y-5">
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label>管理后台安全入口路径 (secure_path)</Label>
              <Input
                className="font-mono"
                value={asStr(formState.secure_path, 'admin')}
                onChange={(e) => setField('secure_path', e.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <Label>人机验证类型 (captcha_type)</Label>
              <Select
                value={asStr(formState.captcha_type, 'turnstile')}
                onChange={(e) => setField('captcha_type', e.target.value)}
              >
                <option value="turnstile">Cloudflare Turnstile</option>
                <option value="recaptcha">Google reCAPTCHA v2</option>
                <option value="recaptcha-v3">Google reCAPTCHA v3</option>
              </Select>
            </div>

            <div className="space-y-1.5 sm:col-span-2">
              <Label>注册邮箱后缀白名单 (逗号分隔)</Label>
              <Input
                value={asStr(formState.email_whitelist_suffix_text)}
                onChange={(e) => setField('email_whitelist_suffix_text', e.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <Label>Turnstile Site Key</Label>
              <Input
                className="font-mono text-xs"
                value={asStr(formState.turnstile_site_key)}
                onChange={(e) => setField('turnstile_site_key', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>Turnstile Secret Key</Label>
              <Input
                type="password"
                className="font-mono text-xs"
                value={asStr(formState.turnstile_secret_key)}
                onChange={(e) => setField('turnstile_secret_key', e.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <Label>reCAPTCHA Site Key</Label>
              <Input
                className="font-mono text-xs"
                value={asStr(formState.recaptcha_site_key)}
                onChange={(e) => setField('recaptcha_site_key', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>reCAPTCHA Secret Key</Label>
              <Input
                type="password"
                className="font-mono text-xs"
                value={asStr(formState.recaptcha_key)}
                onChange={(e) => setField('recaptcha_key', e.target.value)}
              />
            </div>
          </div>

          <div className="flex flex-wrap gap-6 border-t border-border pt-4">
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.email_verify)}
                onCheckedChange={(v) => setField('email_verify', v)}
              />
              <span>注册强制邮箱验证码</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.email_whitelist_enable)}
                onCheckedChange={(v) => setField('email_whitelist_enable', v)}
              />
              <span>启用邮箱后缀白名单</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.captcha_enable)}
                onCheckedChange={(v) => setField('captcha_enable', v)}
              />
              <span>启用注册/发信人机验证</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.password_limit_enable, true)}
                onCheckedChange={(v) => setField('password_limit_enable', v)}
              />
              <span>启用密码试错防爆破限流</span>
            </label>
          </div>

          <div className="flex justify-end">
            <Button
              type="button"
              disabled={saveConfigMutation.isPending}
              onClick={() =>
                saveConfigMutation.mutate([
                  'secure_path',
                  'email_verify',
                  'email_whitelist_enable',
                  'email_whitelist_suffix',
                  'captcha_enable',
                  'captcha_type',
                  'turnstile_site_key',
                  'turnstile_secret_key',
                  'recaptcha_site_key',
                  'recaptcha_key',
                  'password_limit_enable',
                ])
              }
            >
              <Save className="h-4 w-4" />
              <span>保存安全设置</span>
            </Button>
          </div>
        </TabsContent>

        {/* 3. Email & Templates */}
        <TabsContent value="email" className="space-y-5">
          <div className="rounded-xl border border-border bg-surface p-6 space-y-5">
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
              <div className="space-y-1.5">
                <Label>SMTP 服务器地址</Label>
                <Input
                  placeholder="smtp.resend.com"
                  value={asStr(formState.email_host)}
                  onChange={(e) => setField('email_host', e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>SMTP 端口</Label>
                <Input
                  placeholder="465 / 587"
                  value={asStr(formState.email_port)}
                  onChange={(e) => setField('email_port', e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>TLS 加密方式</Label>
                <Select
                  value={asStr(formState.email_encryption, 'tls')}
                  onChange={(e) => setField('email_encryption', e.target.value)}
                >
                  <option value="tls">STARTTLS / TLS</option>
                  <option value="ssl">Implicit SSL (465)</option>
                  <option value="">无加密</option>
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label>SMTP 用户名</Label>
                <Input
                  value={asStr(formState.email_username)}
                  onChange={(e) => setField('email_username', e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>SMTP 密码 / API Key</Label>
                <Input
                  type="password"
                  value={asStr(formState.email_password)}
                  onChange={(e) => setField('email_password', e.target.value)}
                />
              </div>
              <div className="space-y-1.5">
                <Label>发件人地址 (From)</Label>
                <Input
                  placeholder="noreply@example.com"
                  value={asStr(formState.email_from_address)}
                  onChange={(e) => setField('email_from_address', e.target.value)}
                />
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-4">
              <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
                <Switch
                  checked={asBool(formState.remind_mail_enable)}
                  onCheckedChange={(v) => setField('remind_mail_enable', v)}
                />
                <span>启用每日套餐到期与流量阈值自动邮件提醒</span>
              </label>

              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  disabled={testMailMutation.isPending}
                  onClick={() => testMailMutation.mutate()}
                >
                  <Mail className="h-4 w-4" />
                  <span>发送测试邮件</span>
                </Button>
                <Button
                  type="button"
                  disabled={saveConfigMutation.isPending}
                  onClick={() =>
                    saveConfigMutation.mutate([
                      'email_host',
                      'email_port',
                      'email_encryption',
                      'email_username',
                      'email_password',
                      'email_from_address',
                      'remind_mail_enable',
                    ])
                  }
                >
                  <Save className="h-4 w-4" />
                  <span>保存 SMTP 配置</span>
                </Button>
              </div>
            </div>
          </div>

          {/* Mail Template Editor */}
          <div className="rounded-xl border border-border bg-surface p-6 space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <h3 className="text-sm font-semibold text-foreground">邮件 HTML 模板定制</h3>
                <p className="text-xs text-secondary">
                  支持变量占位符（如 {'{{code}}'}, {'{{name}}'}, {'{{url}}'}, {'{{link}}'}）。
                </p>
              </div>
              <Select
                className="w-48"
                value={selectedMailTpl}
                onChange={(e) => setSelectedMailTpl(e.target.value)}
              >
                {(mailTemplatesQuery.data ?? []).map((tpl) => (
                  <option key={tpl.name} value={tpl.name}>
                    {tpl.label} ({tpl.name})
                  </option>
                ))}
              </Select>
            </div>

            <div className="space-y-1.5">
              <Label>邮件主题</Label>
              <Input value={mailSubject} onChange={(e) => setMailSubject(e.target.value)} />
            </div>

            <div className="space-y-1.5">
              <Label>邮件 HTML 正文</Label>
              <Textarea
                rows={6}
                className="font-mono text-xs"
                value={mailContent}
                onChange={(e) => setMailContent(e.target.value)}
              />
            </div>

            <div className="flex justify-end gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => resetMailTplMutation.mutate()}
              >
                <RotateCcw className="h-3.5 w-3.5" />
                <span>重置默认模板</span>
              </Button>
              <Button
                type="button"
                size="sm"
                disabled={saveMailTplMutation.isPending}
                onClick={() => saveMailTplMutation.mutate()}
              >
                <Save className="h-3.5 w-3.5" />
                <span>保存邮件模板</span>
              </Button>
            </div>
          </div>
        </TabsContent>

        {/* 4. Subscribe & Templates */}
        <TabsContent
          value="subscribe"
          className="rounded-xl border border-border bg-surface p-6 space-y-5"
        >
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label>快捷订阅路径前缀 (subscribe_path)</Label>
              <Input
                className="font-mono"
                value={asStr(formState.subscribe_path, 's')}
                onChange={(e) => setField('subscribe_path', e.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <Label>全局默认流量重置方式</Label>
              <Select
                value={asStr(formState.reset_traffic_method, '0')}
                onChange={(e) => setField('reset_traffic_method', Number(e.target.value))}
              >
                <option value="0">每月 1 号重置</option>
                <option value="1">按订单购买日按月重置</option>
                <option value="2">不自动重置</option>
                <option value="3">每年 1 月 1 日重置</option>
                <option value="4">按订单购买日按年重置</option>
              </Select>
            </div>
          </div>

          <div className="flex flex-wrap gap-6">
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.plan_change_enable, true)}
                onCheckedChange={(v) => setField('plan_change_enable', v)}
              />
              <span>允许用户自主变更套餐</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.surplus_enable, true)}
                onCheckedChange={(v) => setField('surplus_enable', v)}
              />
              <span>升级套餐时自动折抵旧套餐剩余价值</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.show_info_to_server_enable)}
                onCheckedChange={(v) => setField('show_info_to_server_enable', v)}
              />
              <span>在订阅节点顶部插入剩余流量与到期虚拟提示节点</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.show_protocol_to_server_enable)}
                onCheckedChange={(v) => setField('show_protocol_to_server_enable', v)}
              />
              <span>节点名称前显示协议标识 ([VLESS] / [Hy2])</span>
            </label>
          </div>

          <div className="grid grid-cols-1 gap-4 border-t border-border pt-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label>Mihomo / Clash.Meta 自定义覆写模板 (留空使用内置规则)</Label>
              <Textarea
                rows={6}
                className="font-mono text-xs"
                value={asStr(formState.subscribe_template_clashmeta)}
                onChange={(e) => setField('subscribe_template_clashmeta', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>Sing-box 自定义覆写模板 (JSON，留空使用内置规则)</Label>
              <Textarea
                rows={6}
                className="font-mono text-xs"
                value={asStr(formState.subscribe_template_singbox)}
                onChange={(e) => setField('subscribe_template_singbox', e.target.value)}
              />
            </div>
          </div>

          <div className="flex justify-end">
            <Button
              type="button"
              disabled={saveConfigMutation.isPending}
              onClick={() =>
                saveConfigMutation.mutate([
                  'subscribe_path',
                  'reset_traffic_method',
                  'plan_change_enable',
                  'surplus_enable',
                  'show_info_to_server_enable',
                  'show_protocol_to_server_enable',
                  'subscribe_template_clashmeta',
                  'subscribe_template_singbox',
                ])
              }
            >
              <Save className="h-4 w-4" />
              <span>保存订阅设置</span>
            </Button>
          </div>
        </TabsContent>

        {/* 5. Server Node Sync */}
        <TabsContent
          value="server"
          className="rounded-xl border border-border bg-surface p-6 space-y-5"
        >
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5 sm:col-span-2">
              <Label>节点全局通讯密钥 (server_token)</Label>
              <Input
                className="font-mono"
                value={asStr(formState.server_token)}
                onChange={(e) => setField('server_token', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>节点拉取配置间隔 (秒, pull_interval)</Label>
              <Input
                type="number"
                value={asStr(formState.server_pull_interval, '60')}
                onChange={(e) => setField('server_pull_interval', Number(e.target.value))}
              />
            </div>
            <div className="space-y-1.5">
              <Label>节点上报流量间隔 (秒, push_interval)</Label>
              <Input
                type="number"
                value={asStr(formState.server_push_interval, '60')}
                onChange={(e) => setField('server_push_interval', Number(e.target.value))}
              />
            </div>
            <div className="space-y-1.5 sm:col-span-2">
              <Label>WebSocket 外部连接地址 (server_ws_url，选填)</Label>
              <Input
                placeholder="wss://panel.example.com/ws"
                className="font-mono"
                value={asStr(formState.server_ws_url)}
                onChange={(e) => setField('server_ws_url', e.target.value)}
              />
            </div>
          </div>

          <div className="flex items-center justify-between border-t border-border pt-4">
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.server_ws_enable, true)}
                onCheckedChange={(v) => setField('server_ws_enable', v)}
              />
              <span>启用 Axum 原生节点 WebSocket 实时状态与设备数广播</span>
            </label>

            <Button
              type="button"
              disabled={saveConfigMutation.isPending}
              onClick={() =>
                saveConfigMutation.mutate([
                  'server_token',
                  'server_pull_interval',
                  'server_push_interval',
                  'server_ws_enable',
                  'server_ws_url',
                ])
              }
            >
              <Save className="h-4 w-4" />
              <span>保存节点通信配置</span>
            </Button>
          </div>
        </TabsContent>

        {/* 6. Invite & Commission */}
        <TabsContent
          value="invite"
          className="rounded-xl border border-border bg-surface p-6 space-y-5"
        >
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
            <div className="space-y-1.5">
              <Label>默认返佣比例 (%)</Label>
              <Input
                type="number"
                value={asStr(formState.invite_commission, '10')}
                onChange={(e) => setField('invite_commission', Number(e.target.value))}
              />
            </div>
            <div className="space-y-1.5">
              <Label>单用户邀请码生成上限</Label>
              <Input
                type="number"
                value={asStr(formState.invite_gen_limit, '5')}
                onChange={(e) => setField('invite_gen_limit', Number(e.target.value))}
              />
            </div>
            <div className="space-y-1.5">
              <Label>最低提现门槛 (元)</Label>
              <Input
                type="number"
                value={asStr(formState.commission_withdraw_limit, '100')}
                onChange={(e) => setField('commission_withdraw_limit', Number(e.target.value))}
              />
            </div>
            <div className="space-y-1.5 sm:col-span-3">
              <Label>支持的提现收款方式 (逗号分隔)</Label>
              <Input
                value={asStr(formState.commission_withdraw_method_text)}
                onChange={(e) => setField('commission_withdraw_method_text', e.target.value)}
              />
            </div>
          </div>

          <div className="flex flex-wrap gap-6 border-t border-border pt-4">
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.invite_force)}
                onCheckedChange={(v) => setField('invite_force', v)}
              />
              <span>开启纯邀请注册制</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.commission_first_time_enable, true)}
                onCheckedChange={(v) => setField('commission_first_time_enable', v)}
              />
              <span>仅首单发放返佣</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.commission_auto_check_enable, true)}
                onCheckedChange={(v) => setField('commission_auto_check_enable', v)}
              />
              <span>佣金自动审核结算</span>
            </label>
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.withdraw_close_enable)}
                onCheckedChange={(v) => setField('withdraw_close_enable', v)}
              />
              <span>关闭佣金提现工单入口（仅允许划转余额）</span>
            </label>
          </div>

          <div className="flex justify-end">
            <Button
              type="button"
              disabled={saveConfigMutation.isPending}
              onClick={() =>
                saveConfigMutation.mutate([
                  'invite_force',
                  'invite_commission',
                  'invite_gen_limit',
                  'commission_withdraw_limit',
                  'commission_withdraw_method',
                  'commission_first_time_enable',
                  'commission_auto_check_enable',
                  'withdraw_close_enable',
                ])
              }
            >
              <Save className="h-4 w-4" />
              <span>保存返佣规则</span>
            </Button>
          </div>
        </TabsContent>

        {/* 7. Telegram Bot */}
        <TabsContent
          value="telegram"
          className="rounded-xl border border-border bg-surface p-6 space-y-5"
        >
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label>Telegram Bot Token</Label>
              <Input
                placeholder="123456789:ABCdefGHIjklMNO..."
                className="font-mono text-xs"
                value={asStr(formState.telegram_bot_token)}
                onChange={(e) => setField('telegram_bot_token', e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label>官方 Telegram 群组链接 (telegram_discuss_link)</Label>
              <Input
                placeholder="https://t.me/your_group"
                value={asStr(formState.telegram_discuss_link)}
                onChange={(e) => setField('telegram_discuss_link', e.target.value)}
              />
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-4">
            <label className="inline-flex items-center gap-2 text-xs font-medium cursor-pointer">
              <Switch
                checked={asBool(formState.telegram_bot_enable)}
                onCheckedChange={(v) => setField('telegram_bot_enable', v)}
              />
              <span>启用 Telegram 机器人通知与用户指令绑定</span>
            </label>

            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="outline"
                disabled={webhookMutation.isPending}
                onClick={() => webhookMutation.mutate()}
              >
                <Send className="h-4 w-4" />
                <span>一键注册 Webhook</span>
              </Button>
              <Button
                type="button"
                disabled={saveConfigMutation.isPending}
                onClick={() =>
                  saveConfigMutation.mutate([
                    'telegram_bot_enable',
                    'telegram_bot_token',
                    'telegram_discuss_link',
                  ])
                }
              >
                <Save className="h-4 w-4" />
                <span>保存 Telegram 配置</span>
              </Button>
            </div>
          </div>
        </TabsContent>
      </Tabs>
    </div>
  );
}
