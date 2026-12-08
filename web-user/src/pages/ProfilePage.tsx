import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Copy, ExternalLink, KeyRound, RefreshCw, Send, Trash2 } from 'lucide-react';
import { type FormEvent, useState } from 'react';
import { ApiRequestError, apiClient, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Card, Switch } from '@/components/ui/controls';
import { ConfirmDialog } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { formatDateTime } from '@/lib/format';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';
import { Glass } from "glisse";


export function ProfilePage() {
  const { t } = useI18n();
  const toast = useToast();
  const queryClient = useQueryClient();

  const [oldPassword, setOldPassword] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [resetConfirmOpen, setResetConfirmOpen] = useState(false);

  const userQuery = useQuery({
    queryKey: ['user', 'info'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/info')),
  });

  const subQuery = useQuery({
    queryKey: ['user', 'subscribe'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/getSubscribe')),
  });

  const commConfigQuery = useQuery({
    queryKey: ['user', 'comm', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/comm/config')),
    staleTime: 120_000,
  });

  const botQuery = useQuery({
    queryKey: ['user', 'telegram-bot'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/telegram/getBotInfo')),
    enabled: commConfigQuery.data?.is_telegram === 1,
    retry: false,
  });

  const sessionsQuery = useQuery({
    queryKey: ['user', 'sessions'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/getActiveSession')),
  });

  const prefMutation = useMutation({
    mutationFn: async (payload: { remind_expire?: boolean; remind_traffic?: boolean }) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/update', {
          body: payload,
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['user', 'info'] });
      toast.success(t('profile.prefSaved'));
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Save failed'),
      );
    },
  });

  const passwordMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/changePassword', {
          body: {
            old_password: oldPassword,
            new_password: newPassword,
          },
        }),
      ),
    onSuccess: () => {
      setOldPassword('');
      setNewPassword('');
      setConfirmPassword('');
      void queryClient.invalidateQueries({ queryKey: ['user', 'sessions'] });
      toast.success(t('profile.passwordSaved'));
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Save failed'),
      );
    },
  });

  const resetSecurityMutation = useMutation({
    mutationFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/resetSecurity')),
    onSuccess: async (newSubUrl) => {
      setResetConfirmOpen(false);
      void queryClient.invalidateQueries({ queryKey: ['user', 'subscribe'] });
      void queryClient.invalidateQueries({ queryKey: ['user', 'info'] });
      try {
        await navigator.clipboard.writeText(newSubUrl);
      } catch {
        // ignore clipboard failure
      }
      toast.success(t('profile.resetSubSuccess'));
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Reset failed'),
      );
    },
  });

  const revokeSessionMutation = useMutation({
    mutationFn: async (sessionId: string) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/removeActiveSession', {
          body: { session_id: sessionId },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['user', 'sessions'] });
      toast.success(t('profile.sessionRevoked'));
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'),
      );
    },
  });

  const handlePasswordSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (newPassword !== confirmPassword) {
      toast.error(t('auth.passwordMismatch'));
      return;
    }
    passwordMutation.mutate();
  };

  const handleCopyBindCommand = async (cmd: string) => {
    try {
      await navigator.clipboard.writeText(cmd);
      toast.success(t('common.copied'));
    } catch {
      toast.error(t('Request failed, please try again later'));
    }
  };

  const user = userQuery.data;
  const sub = subQuery.data;
  const bindCommand = sub?.subscribe_url ? `/bind ${sub.subscribe_url}` : '';
  const botUsername = botQuery.data?.username;
  const discussLink = commConfigQuery.data?.telegram_discuss_link;
  const sessions = sessionsQuery.data ?? [];

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-2xl font-bold tracking-tight text-foreground">{t('profile.title')}</h1>
        {user?.email && <p className="mt-1 text-sm text-secondary">{user.email}</p>}
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-2">
        {/* Change Password */}
        <Card role="region" aria-labelledby="prof-password-heading" className="rounded-2xl p-6">
          <div className="mb-4 flex items-center gap-2">
            <KeyRound className="h-4 w-4 text-brand" />
            <h2 id="prof-password-heading" className="text-base font-bold text-foreground">
              {t('profile.changePassword')}
            </h2>
          </div>

          <form onSubmit={handlePasswordSubmit} className="space-y-4">
            <div className="space-y-1.5">
              <Label htmlFor="prof-old-pw">{t('profile.oldPassword')}</Label>
              <Input
                id="prof-old-pw"
                type="password"
                autoComplete="current-password"
                required
                value={oldPassword}
                onValueChange={setOldPassword}
              />
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="prof-new-pw">{t('profile.newPassword')}</Label>
              <Input
                id="prof-new-pw"
                type="password"
                autoComplete="new-password"
                required
                value={newPassword}
                onValueChange={setNewPassword}
              />
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="prof-confirm-pw">{t('auth.confirmPassword')}</Label>
              <Input
                id="prof-confirm-pw"
                type="password"
                autoComplete="new-password"
                required
                value={confirmPassword}
                onValueChange={setConfirmPassword}
              />
            </div>

            <Button type="submit" loading={passwordMutation.isPending}>
              {t('common.save')}
            </Button>
          </form>
        </Card>

        {/* Subscription Credential Rotation & Email Reminders */}
        <div className="space-y-6">
          <Card
            role="region"
            aria-labelledby="prof-reset-heading"
            className="rounded-2xl p-6 space-y-4"
          >
            <h2 id="prof-reset-heading" className="text-base font-bold text-foreground">
              {t('profile.resetSubTitle')}
            </h2>
            <p className="text-xs text-secondary leading-relaxed">{t('profile.resetSubDesc')}</p>
            {user?.uuid && (
              <Glass variant="regular"
                dir="ltr"
                className="rounded-xl px-3.5 py-2.5 text-left font-mono text-xs text-secondary break-all"
              >
                UUID: {user.uuid}
              </Glass>
            )}
            <Button
              type="button"
              variant="outline"
              icon={<RefreshCw />}
              onClick={() => setResetConfirmOpen(true)}
            >
              {t('profile.resetSubBtn')}
            </Button>
          </Card>

          <Card
            role="region"
            aria-labelledby="prof-notify-heading"
            className="rounded-2xl p-6 space-y-4"
          >
            <h2 id="prof-notify-heading" className="text-base font-bold text-foreground">
              {t('profile.notifications')}
            </h2>

            <div className="flex items-center justify-between gap-4">
              <span id="prof-remind-expire" className="text-sm text-foreground">
                {t('profile.remindExpire')}
              </span>
              <Switch
                aria-labelledby="prof-remind-expire"
                checked={Boolean(user?.remind_expire)}
                disabled={!user || prefMutation.isPending}
                onCheckedChange={(checked) =>
                  prefMutation.mutate({ remind_expire: checked })
                }
              />
            </div>

            <div className="flex items-center justify-between gap-4 border-t border-border pt-4">
              <span id="prof-remind-traffic" className="text-sm text-foreground">
                {t('profile.remindTraffic')}
              </span>
              <Switch
                aria-labelledby="prof-remind-traffic"
                checked={Boolean(user?.remind_traffic)}
                disabled={!user || prefMutation.isPending}
                onCheckedChange={(checked) =>
                  prefMutation.mutate({ remind_traffic: checked })
                }
              />
            </div>
          </Card>
        </div>
      </div>

      {/* Telegram Bot Binding */}
      <Card
        role="region"
        aria-labelledby="prof-telegram-heading"
        className="rounded-2xl p-6 space-y-4"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Send className="h-4 w-4 text-brand" />
            <h2 id="prof-telegram-heading" className="text-base font-bold text-foreground">
              {t('profile.telegramTitle')}
            </h2>
          </div>

          <span className="rounded-lg bg-subtle px-2.5 py-1 text-xs font-medium text-secondary tabular-nums">
            {user?.telegram_id
              ? t('profile.telegramBound', { id: user.telegram_id })
              : t('profile.telegramUnbound')}
          </span>
        </div>

        {bindCommand && (
          <div className="space-y-3 text-sm">
            <p className="text-xs text-secondary">{t('profile.telegramStep1')}</p>
            <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
              <code
                dir="ltr"
                className="flex-1 break-all rounded-xl bg-subtle/60 px-3.5 py-2.5 text-left text-xs text-foreground"
              >
                {bindCommand}
              </code>
              <Button
                type="button"
                variant="outline"
                size="sm"
                icon={<Copy />}
                onClick={() => void handleCopyBindCommand(bindCommand)}
              >
                {t('dash.copySubLink')}
              </Button>
            </div>
          </div>
        )}

        <div className="flex flex-wrap items-center gap-3 pt-1">
          {botUsername && (
            <Button asChild size="sm">
              <a
                href={`https://t.me/${botUsername}`}
                target="_blank"
                rel="noreferrer"
              >
                <span>{t('profile.openTelegramBot')}</span>
                <ExternalLink />
              </a>
            </Button>
          )}
          {discussLink && (
            <Button asChild variant="outline" size="sm">
              <a href={discussLink} target="_blank" rel="noreferrer">
                <span>{t('profile.joinDiscuss')}</span>
                <ExternalLink />
              </a>
            </Button>
          )}
        </div>
      </Card>

      {/* Active Sessions */}
      <Card role="region" aria-labelledby="prof-sessions-heading" className="rounded-2xl p-6">
        <h2 id="prof-sessions-heading" className="mb-4 text-base font-bold text-foreground">
          {t('profile.sessionsTitle')}
        </h2>

        {sessions.length === 0 ? (
          <p className="py-4 text-sm text-secondary">{t('common.empty')}</p>
        ) : (
          <div className="divide-y divide-border">
            {sessions.map((session) => (
              <div
                key={session.id}
                className="flex flex-wrap items-center justify-between gap-3 py-3 text-sm"
              >
                <div>
                  <p className="font-medium text-foreground">{session.name || `#${session.id}`}</p>
                  <p className="mt-0.5 text-xs text-secondary tabular-nums">
                    {formatDateTime(session.last_used_at ?? session.created_at)}
                  </p>
                </div>
                <Button
                  type="button"
                  variant="danger"
                  size="sm"
                  icon={<Trash2 />}
                  disabled={revokeSessionMutation.isPending}
                  onClick={() => revokeSessionMutation.mutate(String(session.id))}
                >
                  {t('profile.revokeSession')}
                </Button>
              </div>
            ))}
          </div>
        )}
      </Card>

      {/* Confirm Reset Subscription Dialog */}
      <ConfirmDialog
        open={resetConfirmOpen}
        onOpenChange={setResetConfirmOpen}
        title={t('profile.resetConfirmTitle')}
        description={t('profile.resetSubDesc')}
        actions={
          <>
            <Button
              type="button"
              variant="outline"
              onClick={() => setResetConfirmOpen(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="danger"
              loading={resetSecurityMutation.isPending}
              onClick={() => resetSecurityMutation.mutate()}
            >
              {t('common.confirm')}
            </Button>
          </>
        }
      />
    </div>
  );
}
