import { useMutation, useQuery } from '@tanstack/react-query';
import { Link, useNavigate } from '@tanstack/react-router';
import { type FormEvent, useEffect, useMemo, useState } from 'react';
import { ApiRequestError, apiClient, unwrapEnvelope } from '@/api/client';
import { AuthShell } from '@/components/layout/AuthShell';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { useAuth } from '@/providers/auth';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

export function RegisterPage() {
  const { t } = useI18n();
  const { setAuthFromResponse } = useAuth();
  const navigate = useNavigate();
  const toast = useToast();

  const [emailInput, setEmailInput] = useState('');
  const [selectedSuffix, setSelectedSuffix] = useState('');
  const [emailCode, setEmailCode] = useState('');
  const [password, setPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [inviteCode, setInviteCode] = useState('');
  const [cooldown, setCooldown] = useState(0);

  const guestConfig = useQuery({
    queryKey: ['guest', 'comm', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/guest/comm/config')),
    staleTime: 300_000,
  });

  const whitelistSuffixes = useMemo(() => {
    const raw = guestConfig.data?.email_whitelist_suffix;
    return Array.isArray(raw) && raw.length > 0 ? raw : null;
  }, [guestConfig.data]);

  useEffect(() => {
    if (whitelistSuffixes && !selectedSuffix) {
      setSelectedSuffix(whitelistSuffixes[0] ?? '');
    }
  }, [whitelistSuffixes, selectedSuffix]);

  // Auto-fill `?code=` invitation parameter and record PV
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const urlCode = params.get('code')?.trim();
    if (!urlCode) return;
    setInviteCode(urlCode);
    void apiClient.POST('/api/v1/passport/comm/pv', {
      body: { invite_code: urlCode },
    });
  }, []);

  // 60-second verification code countdown timer
  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setInterval(() => {
      setCooldown((prev) => (prev > 0 ? prev - 1 : 0));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [cooldown]);

  const resolvedEmail = useMemo(() => {
    const trimmed = emailInput.trim();
    if (!whitelistSuffixes) return trimmed;
    const localPart = trimmed.split('@')[0] ?? '';
    return localPart && selectedSuffix ? `${localPart}@${selectedSuffix}` : '';
  }, [emailInput, whitelistSuffixes, selectedSuffix]);

  const sendCodeMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/passport/comm/sendEmailVerify', {
          body: { email: resolvedEmail },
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

  const registerMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/passport/auth/register', {
          body: {
            email: resolvedEmail,
            password,
            email_code: emailCode.trim() || null,
            invite_code: inviteCode.trim() || null,
          },
        }),
      ),
    onSuccess: (authData) => {
      setAuthFromResponse(authData);
      void navigate({ to: '/dashboard' });
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? t(err.message) : t('Register failed'));
    },
  });

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (password !== confirmPassword) {
      toast.error(t('auth.passwordMismatch'));
      return;
    }
    registerMutation.mutate();
  };

  const isEmailVerify = guestConfig.data?.is_email_verify === 1;
  const isInviteForce = guestConfig.data?.is_invite_force === 1;

  return (
    <AuthShell
      appDescription={guestConfig.data?.app_description}
      logo={guestConfig.data?.logo}
    >
      <div className="mb-7">
        <h1 className="text-2xl sm:text-[1.75rem] font-bold tracking-tight text-foreground">
          {t('auth.registerTitle')}
        </h1>
        <p className="mt-1.5 text-sm text-secondary leading-relaxed">
          {t('auth.registerSubtitle')}
        </p>
      </div>

      <form onSubmit={handleSubmit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor="reg-email">{t('auth.email')}</Label>
          {whitelistSuffixes ? (
            <div className="flex items-center gap-2">
              <Input
                id="reg-email"
                required
                value={emailInput}
                onChange={(e) => setEmailInput(e.target.value.replace(/@.*/, ''))}
                placeholder="username"
                className="flex-1"
              />
              <select
                value={selectedSuffix}
                onChange={(e) => setSelectedSuffix(e.target.value)}
                className="h-10.5 rounded-xl border border-border bg-surface px-3 text-sm text-foreground focus:border-brand focus:outline-none focus:ring-3 focus:ring-brand/15"
              >
                {whitelistSuffixes.map((suffix) => (
                  <option key={suffix} value={suffix}>
                    @{suffix}
                  </option>
                ))}
              </select>
            </div>
          ) : (
            <Input
              id="reg-email"
              type="email"
              autoComplete="email"
              required
              value={emailInput}
              onChange={(e) => setEmailInput(e.target.value)}
              placeholder={t('auth.emailPlaceholder')}
            />
          )}
        </div>

        {isEmailVerify && (
          <div className="space-y-1.5">
            <Label htmlFor="reg-code">{t('auth.emailCode')}</Label>
            <div className="flex items-center gap-2">
              <Input
                id="reg-code"
                required
                value={emailCode}
                onChange={(e) => setEmailCode(e.target.value)}
                placeholder={t('auth.emailCodePlaceholder')}
                className="flex-1 tabular-nums"
              />
              <Button
                type="button"
                variant="outline"
                disabled={!resolvedEmail || cooldown > 0 || sendCodeMutation.isPending}
                onClick={() => sendCodeMutation.mutate()}
                className="shrink-0 tabular-nums"
              >
                {cooldown > 0 ? t('auth.resendIn', { sec: cooldown }) : t('auth.sendCode')}
              </Button>
            </div>
          </div>
        )}

        <div className="space-y-1.5">
          <Label htmlFor="reg-password">{t('auth.password')}</Label>
          <Input
            id="reg-password"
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
          <Label htmlFor="reg-confirm">{t('auth.confirmPassword')}</Label>
          <Input
            id="reg-confirm"
            type="password"
            autoComplete="new-password"
            minLength={8}
            required
            value={confirmPassword}
            onChange={(e) => setConfirmPassword(e.target.value)}
            placeholder={t('auth.passwordPlaceholder')}
          />
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="reg-invite">
            {isInviteForce ? t('auth.inviteCodeRequired') : t('auth.inviteCodeOptional')}
          </Label>
          <Input
            id="reg-invite"
            required={isInviteForce}
            value={inviteCode}
            onChange={(e) => setInviteCode(e.target.value)}
            placeholder={t('auth.inviteCode')}
          />
        </div>

        <Button
          type="submit"
          className="w-full"
          disabled={registerMutation.isPending}
        >
          {t('auth.registerBtn')}
        </Button>

        {guestConfig.data?.tos_url && (
          <p className="text-center text-xs text-muted">
            <a
              href={guestConfig.data.tos_url}
              target="_blank"
              rel="noreferrer"
              className="hover:text-brand underline underline-offset-2"
            >
              {t('auth.agreeTos')}
            </a>
          </p>
        )}
      </form>

      <div className="mt-6 border-t border-border pt-5 text-center text-sm text-secondary">
        <span>{t('auth.hasAccount')} </span>
        <Link to="/login" className="font-medium text-brand hover:underline">
          {t('auth.goLogin')}
        </Link>
      </div>
    </AuthShell>
  );
}
