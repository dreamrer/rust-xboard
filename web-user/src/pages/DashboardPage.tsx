import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import {
  ArrowUpRight,
  Bell,
  Check,
  Copy,
  CreditCard,
  ExternalLink,
  MessageSquare,
  QrCode,
  Receipt,
  Users,
} from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
import { useEffect, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { apiClient, type Schemas, unwrapEnvelope, unwrapRaw } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Progress } from '@/components/ui/controls';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  buildClientSchemeUrl,
  type ClientSchemeTarget,
  formatBytes,
  formatDate,
} from '@/lib/format';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

const SEEN_NOTICE_STORAGE_KEY = 'xboard_seen_notice_id';

const CLIENT_TARGETS: readonly { id: ClientSchemeTarget; label: string }[] = [
  { id: 'clash', label: 'Clash' },
  { id: 'mihomo', label: 'Mihomo' },
  { id: 'singbox', label: 'Sing-box' },
  { id: 'shadowrocket', label: 'Shadowrocket' },
  { id: 'surge', label: 'Surge' },
  { id: 'quantumultx', label: 'Quantumult X' },
] as const;

export function DashboardPage() {
  const { t } = useI18n();
  const toast = useToast();

  const [copiedSub, setCopiedSub] = useState(false);
  const [qrOpen, setQrOpen] = useState(false);
  const [activeNotice, setActiveNotice] = useState<Schemas['NoticeDto'] | null>(null);

  const subQuery = useQuery({
    queryKey: ['user', 'subscribe'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/getSubscribe')),
  });

  const statQuery = useQuery({
    queryKey: ['user', 'stat'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/getStat')),
  });

  const noticesQuery = useQuery({
    queryKey: ['user', 'notices'],
    queryFn: async () => unwrapRaw(await apiClient.GET('/api/v1/user/notice/fetch')),
  });

  const trafficQuery = useQuery({
    queryKey: ['user', 'traffic-log'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/stat/getTrafficLog')),
  });

  const notices = noticesQuery.data?.data ?? [];

  // Auto-popup unread latest announcement once per notice ID
  useEffect(() => {
    const latest = notices[0];
    if (!latest) return;
    try {
      const seenId = window.localStorage.getItem(SEEN_NOTICE_STORAGE_KEY);
      if (seenId !== String(latest.id)) {
        setActiveNotice(latest);
        window.localStorage.setItem(SEEN_NOTICE_STORAGE_KEY, String(latest.id));
      }
    } catch {
      // ignore storage failure
    }
  }, [notices]);

  const handleCopySubUrl = async (url: string) => {
    try {
      await navigator.clipboard.writeText(url);
      setCopiedSub(true);
      toast.success(t('common.copied'));
      window.setTimeout(() => setCopiedSub(false), 2000);
    } catch {
      toast.error(t('Request failed, please try again later'));
    }
  };

  const sub = subQuery.data;
  const hasPlan = Boolean(sub?.plan_id);
  const usedBytes = sub ? sub.u + sub.d : 0;
  const totalBytes = sub?.transfer_enable ?? 0;
  const remainingBytes = Math.max(0, totalBytes - usedBytes);
  const usedPercent = totalBytes > 0 ? Math.min(100, (usedBytes / totalBytes) * 100) : 0;

  const pendingOrders = statQuery.data?.[0] ?? 0;
  const openTickets = statQuery.data?.[1] ?? 0;
  const invitedUsers = statQuery.data?.[2] ?? 0;

  const trafficLogs = trafficQuery.data ?? [];

  return (
    <div className="space-y-6">
      {/* Page Header */}
      <div className="flex flex-col gap-1 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-semibold text-foreground">{t('dash.welcome')}</h1>
          {sub?.email && <p className="text-sm text-secondary">{sub.email}</p>}
        </div>
        <Button asChild variant="outline" size="sm">
          <Link to="/plans">
            <CreditCard className="h-4 w-4" />
            <span>{t('nav.plans')}</span>
          </Link>
        </Button>
      </div>

      {/* Stat Strip */}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <Link
          to="/orders"
          className="flex items-center justify-between rounded-xl border border-border bg-surface p-4 hover:border-brand/50 transition-colors duration-150"
        >
          <div>
            <p className="text-xs font-medium text-secondary">{t('dash.pendingOrders')}</p>
            <p className="mt-1 text-2xl font-semibold text-foreground tabular-nums">
              {pendingOrders}
            </p>
          </div>
          <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-subtle text-secondary">
            <Receipt className="h-4 w-4" />
          </div>
        </Link>

        <Link
          to="/tickets"
          className="flex items-center justify-between rounded-xl border border-border bg-surface p-4 hover:border-brand/50 transition-colors duration-150"
        >
          <div>
            <p className="text-xs font-medium text-secondary">{t('dash.openTickets')}</p>
            <p className="mt-1 text-2xl font-semibold text-foreground tabular-nums">
              {openTickets}
            </p>
          </div>
          <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-subtle text-secondary">
            <MessageSquare className="h-4 w-4" />
          </div>
        </Link>

        <Link
          to="/invites"
          className="flex items-center justify-between rounded-xl border border-border bg-surface p-4 hover:border-brand/50 transition-colors duration-150"
        >
          <div>
            <p className="text-xs font-medium text-secondary">{t('dash.invitedUsers')}</p>
            <p className="mt-1 text-2xl font-semibold text-foreground tabular-nums">
              {invitedUsers}
            </p>
          </div>
          <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-subtle text-secondary">
            <Users className="h-4 w-4" />
          </div>
        </Link>
      </div>

      {/* Subscription Quota & Quick Import */}
      {subQuery.isLoading ? (
        <div className="rounded-xl border border-border bg-surface p-8 text-sm text-secondary">
          {t('common.loading')}
        </div>
      ) : !hasPlan || !sub ? (
        <div className="rounded-xl border border-border bg-surface p-6 sm:p-8">
          <h2 className="text-lg font-semibold text-foreground">{t('dash.noPlanTitle')}</h2>
          <p className="mt-1.5 max-w-xl text-sm text-secondary">{t('dash.noPlanDesc')}</p>
          <div className="mt-5">
            <Button asChild>
              <Link to="/plans">
                <span>{t('dash.buyPlanCta')}</span>
                <ArrowUpRight className="h-4 w-4" />
              </Link>
            </Button>
          </div>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
          {/* Plan & Traffic Progress */}
          <section className="rounded-xl border border-border bg-surface p-6 lg:col-span-7 flex flex-col justify-between gap-6">
            <div className="flex flex-wrap items-start justify-between gap-4">
              <div>
                <span className="text-xs font-medium text-secondary">{t('dash.currentPlan')}</span>
                <h2 className="mt-1 text-xl font-semibold text-foreground">
                  {sub.plan?.name ?? `#${sub.plan_id}`}
                </h2>
              </div>
              <div className="text-right">
                <span className="text-xs font-medium text-secondary">{t('dash.expireAt')}</span>
                <p className="mt-1 text-sm font-semibold text-foreground tabular-nums">
                  {sub.expired_at ? formatDate(sub.expired_at) : t('dash.permanent')}
                </p>
                {sub.reset_day !== null && sub.reset_day !== undefined && sub.reset_day > 0 && (
                  <p className="mt-0.5 text-xs text-brand tabular-nums">
                    {t('dash.resetInDays', { days: sub.reset_day })}
                  </p>
                )}
              </div>
            </div>

            <div className="space-y-2.5">
              <div className="flex items-baseline justify-between gap-2">
                <span className="text-sm text-secondary">{t('dash.remainingTraffic')}</span>
                <span className="text-2xl font-semibold text-foreground tabular-nums">
                  {formatBytes(remainingBytes)}
                </span>
              </div>
              <Progress value={usedPercent} />
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-secondary tabular-nums">
                <span>
                  {t('dash.usedTraffic', {
                    used: formatBytes(usedBytes),
                    total: formatBytes(totalBytes),
                  })}
                </span>
                <span>
                  {t('dash.uploadDownload', {
                    up: formatBytes(sub.u),
                    down: formatBytes(sub.d),
                  })}
                </span>
              </div>
            </div>

            <div className="grid grid-cols-2 gap-4 border-t border-border pt-4 text-sm">
              <div>
                <span className="text-xs text-secondary">{t('dash.speedLimit')}</span>
                <p className="mt-0.5 font-medium text-foreground tabular-nums">
                  {sub.speed_limit ? `${sub.speed_limit} Mbps` : t('dash.unlimitedSpeed')}
                </p>
              </div>
              <div>
                <span className="text-xs text-secondary">{t('dash.deviceLimit')}</span>
                <p className="mt-0.5 font-medium text-foreground tabular-nums">
                  {sub.device_limit ? String(sub.device_limit) : t('dash.unlimitedDevices')}
                </p>
              </div>
            </div>
          </section>

          {/* One-Click Subscription Import */}
          <section className="rounded-xl border border-border bg-surface p-6 lg:col-span-5 flex flex-col justify-between gap-5">
            <div>
              <h2 className="text-base font-semibold text-foreground">{t('dash.quickImport')}</h2>
              <p className="mt-1 text-xs text-secondary leading-relaxed">
                {t('dash.quickImportDesc')}
              </p>

              <div className="mt-4 flex items-center gap-2">
                <Button
                  type="button"
                  className="flex-1"
                  onClick={() => void handleCopySubUrl(sub.subscribe_url)}
                >
                  {copiedSub ? <Check className="h-4 w-4" /> : <Copy className="h-4 w-4" />}
                  <span>{t('dash.copySubLink')}</span>
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setQrOpen(true)}
                >
                  <QrCode className="h-4 w-4" />
                  <span>{t('dash.showQrCode')}</span>
                </Button>
              </div>
            </div>

            <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-2">
              {CLIENT_TARGETS.map((client) => (
                <a
                  key={client.id}
                  href={buildClientSchemeUrl(client.id, sub.subscribe_url)}
                  className="inline-flex items-center justify-between rounded-lg border border-border bg-subtle/40 px-3 py-2 text-xs font-medium text-foreground hover:border-brand/60 hover:bg-brand-soft hover:text-brand transition-colors duration-150"
                >
                  <span>{client.label}</span>
                  <ExternalLink className="h-3.5 w-3.5 opacity-70" />
                </a>
              ))}
            </div>
          </section>
        </div>
      )}

      {/* Announcements & Daily Traffic Log */}
      <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
        {/* Announcements List */}
        <section className="rounded-xl border border-border bg-surface p-6 lg:col-span-5">
          <div className="flex items-center gap-2 mb-4">
            <Bell className="h-4 w-4 text-brand" />
            <h2 className="text-base font-semibold text-foreground">{t('dash.announcements')}</h2>
          </div>

          {notices.length === 0 ? (
            <p className="py-6 text-center text-sm text-secondary">{t('common.empty')}</p>
          ) : (
            <div className="divide-y divide-border">
              {notices.map((notice) => (
                <button
                  key={notice.id}
                  type="button"
                  onClick={() => setActiveNotice(notice)}
                  className="flex w-full items-start justify-between gap-3 py-3 text-left hover:text-brand transition-colors duration-150 cursor-pointer"
                >
                  <div className="min-w-0">
                    <p className="truncate text-sm font-medium text-foreground">{notice.title}</p>
                    <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-muted tabular-nums">
                      <span>{formatDate(notice.created_at)}</span>
                      {notice.tags.map((tag) => (
                        <span
                          key={tag}
                          className="rounded bg-subtle px-1.5 py-0.5 text-[11px] text-secondary"
                        >
                          {tag}
                        </span>
                      ))}
                    </div>
                  </div>
                  <span className="shrink-0 text-xs font-medium text-brand">
                    {t('dash.viewNotice')}
                  </span>
                </button>
              ))}
            </div>
          )}
        </section>

        {/* Daily Traffic Log */}
        <section className="rounded-xl border border-border bg-surface p-6 lg:col-span-7">
          <h2 className="mb-4 text-base font-semibold text-foreground">
            {t('dash.trafficLogTitle')}
          </h2>

          {trafficLogs.length === 0 ? (
            <p className="py-6 text-center text-sm text-secondary">{t('common.empty')}</p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-sm">
                <thead>
                  <tr className="border-b border-border text-xs font-medium text-secondary">
                    <th className="pb-2.5 pr-4">{t('dash.recordDate')}</th>
                    <th className="pb-2.5 pr-4">↑</th>
                    <th className="pb-2.5 pr-4">↓</th>
                    <th className="pb-2.5 text-right">{t('dash.rate')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border tabular-nums">
                  {trafficLogs.slice(0, 10).map((log, idx) => (
                    <tr key={`${log.record_at}-${log.server_rate}-${idx}`}>
                      <td className="py-2.5 pr-4 text-foreground">{formatDate(log.record_at)}</td>
                      <td className="py-2.5 pr-4 text-secondary">{formatBytes(log.u)}</td>
                      <td className="py-2.5 pr-4 text-secondary">{formatBytes(log.d)}</td>
                      <td className="py-2.5 text-right font-medium text-foreground">
                        {String(log.server_rate)}x
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>

      {/* Subscription QR Code Modal */}
      <Dialog open={qrOpen} onOpenChange={setQrOpen}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>{t('dash.qrDialogTitle')}</DialogTitle>
            <DialogDescription>{t('dash.qrDialogDesc')}</DialogDescription>
          </DialogHeader>
          {sub?.subscribe_url && (
            <div className="flex flex-col items-center gap-4 py-2">
              <div className="rounded-xl border border-border bg-white p-3">
                <QRCodeSVG value={sub.subscribe_url} size={208} level="M" />
              </div>
              <p className="w-full break-all rounded-lg bg-subtle p-2.5 text-xs font-mono text-secondary">
                {sub.subscribe_url}
              </p>
            </div>
          )}
        </DialogContent>
      </Dialog>

      {/* Announcement Popup Modal */}
      <Dialog
        open={activeNotice !== null}
        onOpenChange={(open) => {
          if (!open) setActiveNotice(null);
        }}
      >
        <DialogContent className="max-w-xl max-h-[85dvh] overflow-y-auto">
          {activeNotice && (
            <>
              <DialogHeader>
                <DialogTitle>{activeNotice.title}</DialogTitle>
                <DialogDescription className="tabular-nums">
                  {formatDate(activeNotice.created_at)}
                </DialogDescription>
              </DialogHeader>
              {activeNotice.img_url && (
                <img
                  src={activeNotice.img_url}
                  alt={activeNotice.title}
                  className="max-h-56 w-full rounded-lg object-cover border border-border"
                />
              )}
              <div className="xb-markdown text-sm">
                <ReactMarkdown remarkPlugins={[remarkGfm]}>{activeNotice.content}</ReactMarkdown>
              </div>
            </>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
