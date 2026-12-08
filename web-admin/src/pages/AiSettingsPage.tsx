import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Bot, CheckCircle2, KeyRound, Loader2, Plus, Save, TestTube2, Trash2 } from 'lucide-react';
import { useEffect, useState, type FormEvent } from 'react';
import { adminPathParams, apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/controls';
import { Input, Select } from '@/components/ui/input';
import { cn } from '@/lib/utils';
import { useToast } from '@/providers/toast';
import { Glass } from "glisse";


type Provider = Schemas['AiProviderDto'];
type ProviderForm = Schemas['AiProviderSaveRequest'];
type AiSettings = Schemas['AiSettings'];

const PRESETS = [
  { name: '自定义', baseUrl: '', maxTokensField: 'max_tokens' },
  { name: 'OpenAI', baseUrl: 'https://api.openai.com/v1', maxTokensField: 'max_completion_tokens' },
  { name: 'DeepSeek', baseUrl: 'https://api.deepseek.com/v1', maxTokensField: 'max_tokens' },
  { name: 'OpenRouter', baseUrl: 'https://openrouter.ai/api/v1', maxTokensField: 'max_tokens' },
  { name: 'SiliconFlow', baseUrl: 'https://api.siliconflow.cn/v1', maxTokensField: 'max_tokens' },
  { name: 'DashScope', baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1', maxTokensField: 'max_tokens' },
  { name: 'Moonshot', baseUrl: 'https://api.moonshot.cn/v1', maxTokensField: 'max_tokens' },
] as const;

function emptyProvider(): ProviderForm {
  return {
    id: null,
    name: 'Custom',
    driver: 'openai_compatible',
    base_url: '',
    model: '',
    api_key: null,
    context_window: 32_768,
    max_output_tokens: 2_048,
    max_tokens_field: 'max_tokens',
    stream_usage: true,
    timeout_secs: 120,
    allow_private_base_url: false,
    enabled: true,
    is_default: false,
  };
}

function providerForm(row: Provider): ProviderForm {
  return {
    id: row.id,
    name: row.name,
    driver: row.driver,
    base_url: row.base_url,
    model: row.model,
    api_key: null,
    context_window: row.context_window,
    max_output_tokens: row.max_output_tokens,
    max_tokens_field: row.max_tokens_field,
    stream_usage: row.stream_usage,
    timeout_secs: row.timeout_secs,
    allow_private_base_url: row.allow_private_base_url,
    enabled: row.enabled,
    is_default: row.is_default,
  };
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : '请求失败，请稍后重试';
}

export function AiSettingsPage() {
  const toast = useToast();
  const queryClient = useQueryClient();
  const [form, setForm] = useState<ProviderForm>(emptyProvider);
  const [settings, setSettings] = useState<AiSettings>({
    enabled: false,
    user_daily_token_quota: 20_000,
    global_daily_token_quota: 200_000,
    user_daily_request_quota: 50,
    user_rate_per_minute: 6,
    retention_days: 30,
  });
  const [testResult, setTestResult] = useState<string | null>(null);

  const providersQuery = useQuery({
    queryKey: ['admin', 'ai', 'providers'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/ai/provider/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });
  const settingsQuery = useQuery({
    queryKey: ['admin', 'ai', 'settings'],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/ai/settings/fetch', {
          params: { path: adminPathParams() },
        }),
      ),
  });

  useEffect(() => {
    if (settingsQuery.data) setSettings(settingsQuery.data);
  }, [settingsQuery.data]);

  const invalidate = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ['admin', 'ai', 'providers'] }),
      queryClient.invalidateQueries({ queryKey: ['admin', 'ai', 'settings'] }),
    ]);
  };

  const saveMutation = useMutation({
    mutationFn: async (payload: ProviderForm) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/ai/provider/save', {
          params: { path: adminPathParams() },
          body: payload,
        }),
      ),
    onSuccess: async (saved) => {
      setForm(providerForm(saved));
      setTestResult(null);
      toast.success('AI 供应商配置已保存');
      await invalidate();
    },
    onError: (error) => toast.error(errorMessage(error)),
  });

  const testMutation = useMutation({
    mutationFn: async (payload: ProviderForm) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/ai/provider/test', {
          params: { path: adminPathParams() },
          body: payload,
        }),
      ),
    onSuccess: (result) => {
      const text = `连接成功：${result.model}，耗时 ${result.latency_ms} ms`;
      setTestResult(text);
      toast.success(text);
    },
    onError: (error) => {
      setTestResult(null);
      toast.error(errorMessage(error));
    },
  });

  const deleteMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/ai/provider/delete', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: async () => {
      setForm(emptyProvider());
      toast.success('供应商配置已删除');
      await invalidate();
    },
    onError: (error) => toast.error(errorMessage(error)),
  });

  const clearKeyMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/ai/provider/clearKey', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: async (saved) => {
      setForm(providerForm(saved));
      toast.success('API Key 已清除');
      await invalidate();
    },
    onError: (error) => toast.error(errorMessage(error)),
  });

  const settingsMutation = useMutation({
    mutationFn: async (payload: AiSettings) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/ai/settings/save', {
          params: { path: adminPathParams() },
          body: payload,
        }),
      ),
    onSuccess: async (saved) => {
      setSettings(saved);
      toast.success('AI 全局设置已保存');
      await invalidate();
    },
    onError: (error) => toast.error(errorMessage(error)),
  });

  const update = <K extends keyof ProviderForm>(key: K, value: ProviderForm[K]) => {
    setForm((current) => ({ ...current, [key]: value }));
    setTestResult(null);
  };
  const selected = providersQuery.data?.find((provider) => provider.id === form.id);
  const busy = saveMutation.isPending || testMutation.isPending || clearKeyMutation.isPending;

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-semibold text-foreground">AI 助手</h1>
        <p className="mt-1 text-sm text-secondary">配置通用 OpenAI 兼容模型；不读取知识库，不查询或操作用户账户。</p>
      </div>

      <Glass variant="regular" className="rounded-2xl p-5" aria-labelledby="ai-global-title">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 id="ai-global-title" className="text-sm font-semibold">全局开关与成本限制</h2>
            <p className="mt-1 text-xs text-secondary">默认关闭。可统一配置全部用户每日 Token 额度、每日可用次数及速率限制；启用前需有已配置 Key 的默认供应商。</p>
          </div>
          <label className="flex min-h-10 items-center gap-2 text-sm font-medium">
            <Switch
              checked={settings.enabled}
              onCheckedChange={(enabled) => setSettings((current) => ({ ...current, enabled }))}
              aria-label="启用 AI 助手"
            />
            启用 AI 助手
          </label>
        </div>
        <form
          action="/api/v2/{secure_path}/ai/settings/save"
          method="post"
          className="mt-5"
          onSubmit={(event: FormEvent<HTMLFormElement>) => {
            event.preventDefault();
            void settingsMutation.mutateAsync(settings);
          }}
        >
          <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-5">
            <label className="space-y-1.5 text-xs font-medium text-secondary">
            每用户每日 Token 额度
            <Input
              name="user_daily_token_quota"
              type="number"
              required
              min={1}
              max={1_000_000_000}
              value={settings.user_daily_token_quota}
              onChange={(event) => setSettings((current) => ({ ...current, user_daily_token_quota: Number(event.target.value) }))}
              className="text-base"
            />
            </label>
            <label className="space-y-1.5 text-xs font-medium text-secondary">
            每用户每日可用次数
            <Input
              name="user_daily_request_quota"
              type="number"
              required
              min={1}
              max={100_000}
              value={settings.user_daily_request_quota}
              onChange={(event) => setSettings((current) => ({ ...current, user_daily_request_quota: Number(event.target.value) }))}
              className="text-base"
            />
            </label>
            <label className="space-y-1.5 text-xs font-medium text-secondary">
            全站每日 Token 额度
            <Input
              name="global_daily_token_quota"
              type="number"
              required
              min={1}
              max={1_000_000_000_000}
              value={settings.global_daily_token_quota}
              onChange={(event) => setSettings((current) => ({ ...current, global_daily_token_quota: Number(event.target.value) }))}
              className="text-base"
            />
            </label>
            <label className="space-y-1.5 text-xs font-medium text-secondary">
            每用户每分钟请求数
            <Input
              name="user_rate_per_minute"
              type="number"
              required
              min={1}
              max={120}
              value={settings.user_rate_per_minute}
              onChange={(event) => setSettings((current) => ({ ...current, user_rate_per_minute: Number(event.target.value) }))}
              className="text-base"
            />
            </label>
            <label className="space-y-1.5 text-xs font-medium text-secondary">
            会话保留天数
            <Input
              name="retention_days"
              type="number"
              required
              min={1}
              max={365}
              value={settings.retention_days}
              onChange={(event) => setSettings((current) => ({ ...current, retention_days: Number(event.target.value) }))}
              className="text-base"
            />
            </label>
          </div>
          <Button type="submit" className="mt-4" disabled={settingsMutation.isPending}>
            {settingsMutation.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <Save className="h-4 w-4" />}
            保存全局设置
          </Button>
        </form>
      </Glass>

      <div className="grid items-start gap-5 xl:grid-cols-[22rem_minmax(0,1fr)]">
        <Glass variant="regular" className="rounded-2xl p-4" aria-labelledby="ai-provider-list-title">
          <div className="mb-4 flex items-center justify-between">
            <h2 id="ai-provider-list-title" className="text-sm font-semibold">供应商配置</h2>
            <Button type="button" variant="outline" size="sm" onClick={() => { setForm(emptyProvider()); setTestResult(null); }}>
              <Plus className="h-4 w-4" /> 新增
            </Button>
          </div>
          <div className="space-y-2">
            {providersQuery.data?.map((provider) => (
              <article key={provider.id} className={cn('rounded-xl border p-3', provider.id === form.id ? 'border-brand/40 bg-brand-soft/40' : 'border-border')}>
                <Button type="button" variant="ghost" className="w-full text-start" onClick={() => { setForm(providerForm(provider)); setTestResult(null); }}>
                  <span className="flex items-center justify-between gap-2">
                    <span className="truncate text-sm font-medium">{provider.name}</span>
                    {provider.is_default && <span className="rounded-md bg-brand-soft px-2 py-0.5 text-xs text-brand">默认</span>}
                  </span>
                  <span className="mt-1 block truncate text-xs text-secondary">{provider.model}</span>
                  <span className="mt-2 block text-xs text-muted">
                    {provider.enabled ? '已启用' : '已停用'} · {provider.has_key ? 'Key 已配置' : 'Key 未配置'}
                  </span>
                </Button>
                {!provider.is_default && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="mt-2 text-danger"
                    disabled={deleteMutation.isPending}
                    onClick={() => {
                      if (window.confirm(`确定删除 ${provider.name} 吗？历史会话会保留模型快照。`)) {
                        void deleteMutation.mutateAsync(provider.id);
                      }
                    }}
                  >
                    <Trash2 className="h-3.5 w-3.5" /> 删除
                  </Button>
                )}
              </article>
            ))}
            {providersQuery.data?.length === 0 && <p className="py-8 text-center text-sm text-muted">尚未配置供应商</p>}
          </div>
        </Glass>

        <Glass variant="regular" className="rounded-2xl p-5" aria-labelledby="ai-provider-editor-title">
          <div className="mb-5 flex items-start gap-3">
            <div className="rounded-xl bg-brand-soft p-2 text-brand"><Bot className="h-5 w-5" /></div>
            <div>
              <h2 id="ai-provider-editor-title" className="text-sm font-semibold">{form.id ? '编辑供应商' : '新增供应商'}</h2>
              <p className="mt-1 text-xs text-secondary">预设只填充协议地址，模型名称可自由输入。</p>
            </div>
          </div>
          <form
            action="/api/v2/{secure_path}/ai/provider/save"
            method="post"
            onSubmit={(event) => {
              event.preventDefault();
              void saveMutation.mutateAsync(form);
            }}
          >
            <div className="grid gap-4 md:grid-cols-2">
              <label className="space-y-1.5 text-xs font-medium text-secondary">
                供应商预设
                <Select
                  name="preset"
                  value={PRESETS.find((preset) => preset.baseUrl === form.base_url)?.name ?? '自定义'}
                  onChange={(event) => {
                    const preset = PRESETS.find((item) => item.name === event.target.value) ?? PRESETS[0];
                    setForm((current) => ({
                      ...current,
                      name: preset.name,
                      base_url: preset.baseUrl,
                      max_tokens_field: preset.maxTokensField,
                    }));
                    setTestResult(null);
                  }}
                  className="text-base"
                >
                  {PRESETS.map((preset) => <option key={preset.name} value={preset.name}>{preset.name}</option>)}
                </Select>
              </label>
              <label className="space-y-1.5 text-xs font-medium text-secondary">
                配置名称
                <Input name="name" required maxLength={64} value={form.name} onChange={(event) => update('name', event.target.value)} className="text-base" />
              </label>
              <label className="space-y-1.5 text-xs font-medium text-secondary md:col-span-2">
                Base URL（API 根路径）
                <Input
                  name="base_url"
                  type="url"
                  required
                  maxLength={512}
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  placeholder="https://api.example.com/v1"
                  value={form.base_url}
                  onChange={(event) => update('base_url', event.target.value)}
                  className="text-base"
                />
              </label>
              <label className="space-y-1.5 text-xs font-medium text-secondary md:col-span-2">
                自定义模型名称
                <Input
                  name="model"
                  required
                  maxLength={160}
                  autoComplete="off"
                  spellCheck={false}
                  placeholder="例如 provider/model-name"
                  value={form.model}
                  onChange={(event) => update('model', event.target.value)}
                  className="text-base"
                />
              </label>
              <label className="space-y-1.5 text-xs font-medium text-secondary md:col-span-2">
                API Key {form.id ? '（留空保留原 Key）' : ''}
                <Input
                  name="api_key"
                  type="password"
                  autoComplete="new-password"
                  placeholder={selected?.has_key ? '已配置，输入新值可替换' : '输入供应商 API Key'}
                  value={form.api_key ?? ''}
                  onChange={(event) => update('api_key', event.target.value)}
                  className="text-base"
                />
              </label>
            </div>

            {form.id && selected?.has_key && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="mt-2 text-danger"
                disabled={busy}
                onClick={() => {
                  if (window.confirm('确定永久清除该供应商已保存的 API Key 吗？')) {
                    void clearKeyMutation.mutateAsync(form.id!);
                  }
                }}
              >
                <KeyRound className="h-3.5 w-3.5" /> 清除已保存 Key
              </Button>
            )}

            <fieldset className="mt-5 rounded-xl border border-border p-4">
              <legend className="px-1 text-xs font-semibold text-foreground">模型能力与兼容参数</legend>
              <div className="grid gap-4 md:grid-cols-2">
                <label className="space-y-1.5 text-xs font-medium text-secondary">
                  上下文 Token 上限
                  <Input name="context_window" type="number" required min={1_024} max={1_000_000} step={1} value={form.context_window} onChange={(event) => update('context_window', Number(event.target.value))} className="text-base" />
                </label>
                <label className="space-y-1.5 text-xs font-medium text-secondary">
                  最大输出 Token
                  <Input name="max_output_tokens" type="number" required min={1} max={999_488} value={form.max_output_tokens} onChange={(event) => update('max_output_tokens', Number(event.target.value))} className="text-base" />
                </label>
                <label className="space-y-1.5 text-xs font-medium text-secondary">
                  最大 Token 请求字段
                  <Select name="max_tokens_field" value={form.max_tokens_field} onChange={(event) => update('max_tokens_field', event.target.value)} className="text-base">
                    <option value="max_tokens">max_tokens（多数兼容服务）</option>
                    <option value="max_completion_tokens">max_completion_tokens（新版 OpenAI）</option>
                  </Select>
                </label>
                <label className="space-y-1.5 text-xs font-medium text-secondary">
                  请求空闲超时（秒）
                  <Input name="timeout_secs" type="number" required min={5} max={600} value={form.timeout_secs} onChange={(event) => update('timeout_secs', Number(event.target.value))} className="text-base" />
                </label>
              </div>
              <p className="mt-3 text-xs leading-5 text-secondary">最高 1M 仅在供应商和模型实际支持时可用。系统按该上限裁剪历史并预留输出空间，不会为普通模型强行开启 1M。</p>
              <div className="mt-4 grid gap-3 sm:grid-cols-2">
                <label className="flex min-h-10 items-center gap-2 text-xs font-medium text-secondary">
                  <Switch checked={form.stream_usage} onCheckedChange={(value) => update('stream_usage', value)} aria-label="请求流式 Token 用量" />
                  请求流式 Token 用量
                </label>
                <label className="flex min-h-10 items-center gap-2 text-xs font-medium text-secondary">
                  <Switch checked={form.allow_private_base_url} onCheckedChange={(value) => update('allow_private_base_url', value)} aria-label="允许内网或 HTTP 地址" />
                  允许内网或 HTTP 地址（自托管）
                </label>
                <label className="flex min-h-10 items-center gap-2 text-xs font-medium text-secondary">
                  <Switch checked={form.enabled} onCheckedChange={(value) => update('enabled', value)} aria-label="启用该供应商" />
                  启用该供应商
                </label>
                <label className="flex min-h-10 items-center gap-2 text-xs font-medium text-secondary">
                  <Switch checked={form.is_default} onCheckedChange={(value) => update('is_default', value)} aria-label="设为默认供应商" />
                  设为默认供应商
                </label>
              </div>
            </fieldset>

            {testResult && <p className="mt-4 flex items-center gap-2 rounded-xl bg-success/10 px-3 py-2 text-sm text-success" role="status"><CheckCircle2 className="h-4 w-4" />{testResult}</p>}
            <div className="mt-5 flex flex-wrap gap-2">
              <Button type="submit" disabled={busy}>
                {saveMutation.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <Save className="h-4 w-4" />}
                保存供应商
              </Button>
              <Button type="button" variant="outline" disabled={busy} onClick={() => void testMutation.mutateAsync(form)}>
                {testMutation.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <TestTube2 className="h-4 w-4" />}
                测试真实聊天连接
              </Button>
            </div>
          </form>
        </Glass>
      </div>
    </div>
  );
}
