import { zodResolver } from '@hookform/resolvers/zod';
import { useMutation } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { Glass } from 'glisse';
import { Moon, Sun } from 'lucide-react';
import { useForm } from 'react-hook-form';
import { z } from 'zod';
import {
  ApiRequestError,
  apiClient,
  getSecurePath,
  setSecurePath,
  unwrapEnvelope,
} from '@/api/client';
import { AppBackdrop } from '@/components/ui/backdrop';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { useAdminAuth } from '@/providers/auth';
import { useTheme } from '@/providers/theme';
import { useToast } from '@/providers/toast';

const loginSchema = z.object({
  email: z.string().trim().min(1, '请输入管理员邮箱'),
  password: z.string().min(1, '请输入管理员密码'),
  securePath: z.string().trim().min(1, '安全路径不能为空'),
});

type LoginFormValues = z.infer<typeof loginSchema>;

export function LoginPage() {
  const { setAdminAuth } = useAdminAuth();
  const { theme, toggleTheme } = useTheme();
  const navigate = useNavigate();
  const toast = useToast();

  const isInjectedSecurePath =
    typeof window !== 'undefined' && Boolean(window.__XBOARD_SECURE_PATH__);

  const form = useForm<LoginFormValues>({
    resolver: zodResolver(loginSchema),
    defaultValues: {
      email: '',
      password: '',
      securePath: getSecurePath(),
    },
  });

  const loginMutation = useMutation({
    mutationFn: async (values: LoginFormValues) => {
      if (!isInjectedSecurePath) {
        setSecurePath(values.securePath);
      }
      const auth = unwrapEnvelope(
        await apiClient.POST('/api/v1/passport/auth/login', {
          body: {
            email: values.email,
            password: values.password,
          },
        }),
      );
      if (!auth.is_admin) {
        throw new ApiRequestError('当前账号不具备管理员权限', 403);
      }
      return { auth, email: values.email };
    },
    onSuccess: ({ auth, email }) => {
      setAdminAuth(auth, email);
      void navigate({ to: '/dashboard' });
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '登录失败，请检查账号或密码');
    },
  });

  return (
    <div className="min-h-dvh grid grid-cols-1 lg:grid-cols-12 text-foreground">
      <AppBackdrop />
      {/* Left Engineering Showcase Stage */}
      <aside className="relative hidden lg:flex lg:col-span-5 xl:col-span-6 flex-col justify-between overflow-hidden bg-[#060b18] p-10 xl:p-14 text-slate-100">
        <svg
          viewBox="0 0 800 900"
          fill="none"
          className="pointer-events-none absolute inset-0 h-full w-full object-cover opacity-90"
          aria-hidden="true"
        >
          <defs>
            <radialGradient id="adm-glow-1" cx="20%" cy="22%" r="65%">
              <stop offset="0%" stopColor="#2563eb" stopOpacity="0.34" />
              <stop offset="55%" stopColor="#1e3a8a" stopOpacity="0.12" />
              <stop offset="100%" stopColor="#060b18" stopOpacity="0" />
            </radialGradient>
            <linearGradient id="adm-grid-line" x1="0" y1="0" x2="800" y2="900" gradientUnits="userSpaceOnUse">
              <stop offset="0%" stopColor="#60a5fa" stopOpacity="0.45" />
              <stop offset="60%" stopColor="#2563eb" stopOpacity="0.16" />
              <stop offset="100%" stopColor="#64748b" stopOpacity="0.04" />
            </linearGradient>
          </defs>
          <rect width="800" height="900" fill="url(#adm-glow-1)" />
          <circle cx="700" cy="170" r="320" stroke="url(#adm-grid-line)" strokeWidth="1.2" />
          <circle cx="700" cy="170" r="480" stroke="url(#adm-grid-line)" strokeWidth="1" strokeDasharray="6 8" />
          <circle cx="700" cy="170" r="640" stroke="url(#adm-grid-line)" strokeWidth="1" />
          <path d="M-40 650 L 840 310" stroke="url(#adm-grid-line)" strokeWidth="1.2" />
          <path d="M-40 740 L 840 430" stroke="url(#adm-grid-line)" strokeWidth="0.9" />
          <circle cx="380" cy="488" r="4.5" fill="#60a5fa" />
          <circle cx="380" cy="488" r="13" stroke="#60a5fa" strokeOpacity="0.28" />
          <circle cx="575" cy="358" r="4" fill="#93c5fd" />
        </svg>

        <div className="relative z-10 flex items-center gap-3">
          <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-blue-500/20 ring-1 ring-blue-300/30 text-blue-300">
            <svg viewBox="0 0 24 24" fill="none" className="h-5 w-5" aria-hidden="true">
              <path
                d="M4 12C4 7.58172 7.58172 4 12 4C16.4183 4 20 7.58172 20 12C20 16.4183 16.4183 20 12 20"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
              />
              <path
                d="M7.5 16.5L16.5 7.5M16.5 7.5H11M16.5 7.5V13"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
          </div>
          <span className="font-[var(--font-display)] text-xl font-bold tracking-tight text-white">
            Xboard Admin
          </span>
        </div>

        <div className="relative z-10 max-w-lg space-y-3.5">
          <h2 className="font-[var(--font-display)] text-3xl xl:text-4xl font-semibold leading-[1.16] tracking-tight text-white">
            集中管控全球节点编排、订阅账务与系统运行状态
          </h2>
          <p className="text-sm leading-relaxed text-slate-300/80">
            支持实时节点心跳同步、多网关收银结算、三级邀请返佣及操作审计追踪。
          </p>
        </div>
      </aside>

      {/* Right Login Form */}
      <Glass variant="regular" className="flex min-h-dvh flex-col justify-between lg:col-span-7 xl:col-span-6 p-5 sm:p-8">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2.5 lg:invisible">
            <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-brand text-brand-fg">
              <svg viewBox="0 0 24 24" fill="none" className="h-4 w-4" aria-hidden="true">
                <path
                  d="M4 12C4 7.58172 7.58172 4 12 4C16.4183 4 20 7.58172 20 12C20 16.4183 16.4183 20 12 20"
                  stroke="currentColor"
                  strokeWidth="2.2"
                  strokeLinecap="round"
                />
                <path
                  d="M7.5 16.5L16.5 7.5M16.5 7.5H11M16.5 7.5V13"
                  stroke="currentColor"
                  strokeWidth="2.2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            </div>
            <span className="font-[var(--font-display)] text-base font-bold tracking-tight">
              Xboard 管理控制台
            </span>
          </div>
          <Button variant="outline" size="icon" onClick={toggleTheme} aria-label="切换主题">
            {theme === 'dark' ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
          </Button>
        </div>

        <Glass variant="regular" className="mx-auto w-full max-w-[410px] rounded-2xl p-6 sm:p-8 lg:border-0 lg:bg-transparent lg:p-2 lg:shadow-none">
          <h1 className="text-2xl font-bold tracking-tight text-foreground">管理员身份认证</h1>
          <p className="mt-1.5 text-sm text-secondary">
            请使用具备管理员权限的账号登录系统运维与财务后台。
          </p>

          <form
            onSubmit={form.handleSubmit((vals) => loginMutation.mutate(vals))}
            className="mt-7 space-y-4"
          >
            <div className="space-y-1.5">
              <Label htmlFor="admin-email">管理员邮箱</Label>
              <Input
                id="admin-email"
                type="text"
                inputMode="email"
                autoComplete="username"
                autoCapitalize="none"
                placeholder="admin@example.com"
                {...form.register('email')}
              />
              {form.formState.errors.email && (
                <p className="text-xs text-danger">{form.formState.errors.email.message}</p>
              )}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="admin-password">登录密码</Label>
              <Input
                id="admin-password"
                type="password"
                autoComplete="current-password"
                placeholder="请输入管理员密码"
                {...form.register('password')}
              />
              {form.formState.errors.password && (
                <p className="text-xs text-danger">{form.formState.errors.password.message}</p>
              )}
            </div>

            {!isInjectedSecurePath && (
              <div className="space-y-1.5">
                <Label htmlFor="admin-secure-path">后台安全路径 (secure_path)</Label>
                <Input
                  id="admin-secure-path"
                  placeholder="admin"
                  className="font-mono"
                  {...form.register('securePath')}
                />
                {form.formState.errors.securePath && (
                  <p className="text-xs text-danger">{form.formState.errors.securePath.message}</p>
                )}
              </div>
            )}

            <Button type="submit" size="lg" className="w-full mt-2" disabled={loginMutation.isPending}>
              {loginMutation.isPending ? '正在验证权限...' : '进入管理后台'}
            </Button>
          </form>
        </Glass>

        <div className="text-center text-xs text-muted lg:text-left lg:px-2">
          Xboard Admin Console
        </div>
      </Glass>
    </div>
  );
}
