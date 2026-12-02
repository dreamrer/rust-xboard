import { useMutation, useQuery } from '@tanstack/react-query';
import { Link, useNavigate } from '@tanstack/react-router';
import { type FormEvent, useEffect, useState } from 'react';
import { ApiRequestError, apiClient, unwrapEnvelope } from '@/api/client';
import { AuthShell } from '@/components/layout/AuthShell';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

export function ForgotPasswordPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const toast = useToast();

  const [email, setEmail] = useState('');
  const [emailCode, setEmailCode] = useState('');
  const [password, setPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [cooldown, setCooldown] = useState(0);

  const guestConfig = useQuery({
    queryKey: ['guest', 'comm', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/guest/comm/config')),
    staleTime: 300_000,
  });

  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setInterval(() => {
      setCooldown((prev) => (prev > 0 ? prev - 1 : 0));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [cooldown]);

  const sendCodeMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/passport/comm/sendEmailVerify', {
          body: { email: email.trim() },
        }),
      ),
    onSuccess: () => {
      setCooldown(60);
      toast.success(t('auth.codeSent'));
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'));
    },
  });

  const resetMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/passport/auth/forget', {
          body: {
            email: email.trim(),
            email_code: emailCode.trim(),
            password,
          },
        }),
      ),
    onSuccess: () => {
      toast.success(t('auth.resetSuccess'));
      void navigate({ to: '/login' });
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? t(err.message) : t('Reset failed'));
    },
  });

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (password !== confirmPassword) {
      toast.error(t('auth.passwordMismatch'));
      return;
    }
    resetMutation.mutate();
  };

  return (
    <AuthShell
      appDescription={guestConfig.data?.app_description}
      logo={guestConfig.data?.logo}
    >
      <div className="mb-7">
        <h1 className="text-2xl sm:text-[1.75rem] font-bold tracking-tight text-foreground">
          {t('auth.forgotTitle')}
        </h1>
        <p className="mt-1.5 text-sm text-secondary leading-relaxed">{t('auth.forgotSubtitle')}</p>
      </div>

      <form onSubmit={handleSubmit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor="forgot-email">{t('auth.email')}</Label>
          <Input
            id="forgot-email"
            type="email"
            autoComplete="email"
            required
            value={email}
            onChange={(e) => setEmail(e.target.value)}
            placeholder={t('auth.emailPlaceholder')}
          />
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="forgot-code">{t('auth.emailCode')}</Label>
          <div className="flex items-center gap-2">
            <Input
              id="forgot-code"
              required
              value={emailCode}
              onChange={(e) => setEmailCode(e.target.value)}
              placeholder={t('auth.emailCodePlaceholder')}
              className="flex-1 tabular-nums"
            />
            <Button
              type="button"
              variant="outline"
              disabled={!email.trim() || cooldown > 0 || sendCodeMutation.isPending}
              onClick={() => sendCodeMutation.mutate()}
              className="shrink-0 tabular-nums"
            >
              {cooldown > 0 ? t('auth.resendIn', { sec: cooldown }) : t('auth.sendCode')}
            </Button>
          </div>
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="forgot-password">{t('auth.newPassword')}</Label>
          <Input
            id="forgot-password"
            type="password"
            autoComplete="new-password"
            minLength={8}
            required
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder={t('auth.passwordPlaceholder')}
          />
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="forgot-confirm">{t('auth.confirmPassword')}</Label>
          <Input
            id="forgot-confirm"
            type="password"
            autoComplete="new-password"
            minLength={8}
            required
            value={confirmPassword}
            onChange={(e) => setConfirmPassword(e.target.value)}
            placeholder={t('auth.passwordPlaceholder')}
          />
        </div>

        <Button
          type="submit"
          className="w-full"
          disabled={resetMutation.isPending}
        >
          {t('auth.resetBtn')}
        </Button>
      </form>

      <div className="mt-6 border-t border-border pt-5 text-center text-sm text-secondary">
        <Link to="/login" className="font-medium text-brand hover:underline">
          {t('auth.goLogin')}
        </Link>
      </div>
    </AuthShell>
  );
}
