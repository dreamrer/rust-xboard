import { zodResolver } from '@hookform/resolvers/zod';
import { useMutation } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { Moon, Shield, Sun } from 'lucide-react';
import { useForm } from 'react-hook-form';
import { z } from 'zod';
import {
  ApiRequestError,
  apiClient,
  getSecurePath,
  setSecurePath,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { useAdminAuth } from '@/providers/auth';
import { useTheme } from '@/providers/theme';
import { useToast } from '@/providers/toast';

const loginSchema = z.object({
  email: z.string().trim().email('请输入有效的管理员邮箱'),
  password: z.string().min(6, '密码长度至少 6 位'),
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
    <div className="min-h-dvh flex flex-col justify-between bg-background p-4 sm:p-8">
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2.5">
          <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand text-brand-fg">
            <Shield className="h-4 w-4" />
          </div>
          <span className="text-base font-semibold tracking-tight">Xboard 管理控制台</span>
        </div>
        <Button variant="ghost" size="icon" onClick={toggleTheme} aria-label="切换主题">
          {theme === 'dark' ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
        </Button>
      </div>

      <div className="mx-auto w-full max-w-md rounded-xl border border-border bg-surface p-6 sm:p-8 shadow-sm">
        <h1 className="text-xl font-semibold text-foreground">管理员身份认证</h1>
        <p className="mt-1 text-xs text-secondary">
          请使用具备管理员权限的账号登录系统运维与财务后台。
        </p>

        <form
          onSubmit={form.handleSubmit((vals) => loginMutation.mutate(vals))}
          className="mt-6 space-y-4"
        >
          <div className="space-y-1.5">
            <Label htmlFor="admin-email">管理员邮箱</Label>
            <Input
              id="admin-email"
              type="email"
              autoComplete="email"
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

          <Button type="submit" className="w-full" disabled={loginMutation.isPending}>
            {loginMutation.isPending ? '正在验证权限...' : '进入管理后台'}
          </Button>
        </form>
      </div>

      <div className="text-center text-xs text-muted">Xboard Rust + PostgreSQL + React 19</div>
    </div>
  );
}
