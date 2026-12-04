import { useMutation, useQuery } from '@tanstack/react-query';
import { Link, useNavigate } from '@tanstack/react-router';
import { type FormEvent, useEffect, useState } from 'react';
import { ApiRequestError, apiClient, unwrapEnvelope } from '@/api/client';
import { LoginShell } from '@/components/layout/LoginShell';
import { ArrowRight, Eye, EyeOff, LockKeyhole, Mail } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/controls';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { useAuth } from '@/providers/auth';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

export function LoginPage() {
  const { t } = useI18n();
  const { setAuthFromResponse } = useAuth();
  const navigate = useNavigate();
  const toast = useToast();

  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [magicEmail, setMagicEmail] = useState('');

  const guestConfig = useQuery({
    queryKey: ['guest', 'comm', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/guest/comm/config')),
    staleTime: 300_000,
  });

  // Automatically exchange `?verify=` magic link token if present in URL
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const verifyToken = params.get('verify');
    if (!verifyToken) return;

    let cancelled = false;
    void (async () => {
      try {
        const authData = unwrapEnvelope(
          await apiClient.GET('/api/v1/passport/auth/token2Login', {
            params: { query: { verify: verifyToken } },
          }),
        );
        if (!cancelled) {
          setAuthFromResponse(authData);
          void navigate({ to: '/dashboard' });
        }
      } catch (err) {
        if (!cancelled && err instanceof ApiRequestError) {
          toast.error(t(err.message));
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [navigate, setAuthFromResponse, t, toast]);

  const loginMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/passport/auth/login', {
          body: { email: email.trim(), password },
        }),
      ),
    onSuccess: (authData) => {
      setAuthFromResponse(authData);
      void navigate({ to: '/dashboard' });
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'));
    },
  });

  const magicLinkMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/passport/auth/loginWithMailLink', {
          body: { email: magicEmail.trim(), redirect: '/dashboard' },
        }),
      ),
    onSuccess: () => {
      toast.success(t('auth.magicLinkSent'));
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'));
    },
  });

  const handlePasswordSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!email.trim() || !password) return;
    loginMutation.mutate();
  };

  const handleMagicSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!magicEmail.trim()) return;
    magicLinkMutation.mutate();
  };

  return (
    <LoginShell
      description={guestConfig.data?.app_description}
      logo={guestConfig.data?.logo}
    >
      <div className="mb-7">
        <h1 className="text-2xl sm:text-[1.75rem] font-bold tracking-tight text-foreground">
          {t('auth.signInTitle')}
        </h1>
        <p className="mt-1.5 text-sm text-secondary leading-relaxed">{t('auth.signInSubtitle')}</p>
      </div>

      <Tabs defaultValue="password" className="w-full">
        <TabsList className="grid w-full grid-cols-2 mb-6">
          <TabsTrigger value="password">{t('auth.passwordTab')}</TabsTrigger>
          <TabsTrigger value="magic">{t('auth.magicLinkTab')}</TabsTrigger>
        </TabsList>

        <TabsContent value="password">
          <form onSubmit={handlePasswordSubmit} className="space-y-4">
            <div className="space-y-1.5">
              <Label htmlFor="login-email">{t('auth.email')}</Label>
              <div className="login-field">
                <Mail aria-hidden="true" />
                <Input
                id="login-email"
                type="email"
                autoComplete="email"
                required
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                placeholder={t('auth.emailPlaceholder')}
              />

              </div>
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center justify-between">
                <Label htmlFor="login-password">{t('auth.password')}</Label>
                <Link
                  to="/forgot-password"
                  className="text-xs font-medium text-brand hover:underline"
                >
                  {t('auth.forgotLink')}
                </Link>
              </div>
              <div className="login-field">
                <LockKeyhole aria-hidden="true" />
                <Input
                id="login-password"
                type={showPassword ? "text" : "password"}
                autoComplete="current-password"
                required
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={t('auth.passwordPlaceholder')}
              />
                <button type="button" className="login-reveal" aria-label={t('login.showPassword')} aria-pressed={showPassword} onClick={() => setShowPassword(!showPassword)}>
                  {showPassword ? <EyeOff /> : <Eye />}
                </button>
              </div>
            </div>

            <Button
              type="submit"
              className="w-full"
              disabled={loginMutation.isPending}
            >
              {t('auth.signInBtn')} <ArrowRight size={20} aria-hidden="true" />
            </Button>
          </form>
        </TabsContent>

        <TabsContent value="magic">
          <form onSubmit={handleMagicSubmit} className="space-y-4">
            <div className="space-y-1.5">
              <Label htmlFor="magic-email">{t('auth.email')}</Label>
              <div className="login-field">
                <Mail aria-hidden="true" />
                <Input
                id="magic-email"
                type="email"
                autoComplete="email"
                required
                value={magicEmail}
                onChange={(e) => setMagicEmail(e.target.value)}
                placeholder={t('auth.emailPlaceholder')}
              />

              </div>
            </div>

            <Button
              type="submit"
              className="w-full"
              disabled={magicLinkMutation.isPending}
            >
              {t('auth.sendMagicLinkBtn')}
            </Button>
          </form>
        </TabsContent>
      </Tabs>

      <div className="mt-6 border-t border-border pt-5 text-center text-sm text-secondary">
        <span>{t('auth.noAccount')} </span>
        <Link to="/register" className="font-medium text-brand hover:underline">
          {t('auth.goRegister')}
        </Link>
      </div>
    </LoginShell>
  );
}
