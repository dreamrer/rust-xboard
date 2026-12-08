import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link, useParams } from '@tanstack/react-router';
import { ArrowLeft, Lock, Send } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { ApiRequestError, apiClient, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/controls';
import { Textarea } from '@/components/ui/input';
import { formatDateTime } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';
import { Glass } from "glisse";


export function TicketDetailPage({ ticketId: ticketIdProp }: { ticketId?: number } = {}) {
  const params = useParams({ strict: false });
  const parsedParam = Number.parseInt(params.ticketId ?? '', 10);
  const ticketId = ticketIdProp ?? (Number.isFinite(parsedParam) ? parsedParam : 0);
  const { t } = useI18n();
  const toast = useToast();
  const queryClient = useQueryClient();

  const [replyText, setReplyText] = useState('');
  const bottomRef = useRef<HTMLDivElement | null>(null);

  const ticketQuery = useQuery({
    queryKey: ['user', 'ticket', ticketId],
    queryFn: async () => {
      const res = unwrapEnvelope(
        await apiClient.GET('/api/v1/user/ticket/fetch', {
          params: { query: { id: ticketId } },
        }),
      );
      if (Array.isArray(res)) {
        return res.find((item) => item.id === ticketId) ?? null;
      }
      return res;
    },
    refetchInterval: (query) => (query.state.data?.status === 0 ? 5000 : false),
  });

  const ticket = ticketQuery.data;
  const messages = ticket?.message ?? [];

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: 'smooth', block: 'end' });
  }, [messages.length]);

  const replyMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/ticket/reply', {
          body: { id: ticketId, message: replyText.trim() },
        }),
      ),
    onSuccess: () => {
      setReplyText('');
      void queryClient.invalidateQueries({ queryKey: ['user', 'ticket', ticketId] });
      void queryClient.invalidateQueries({ queryKey: ['user', 'tickets'] });
      toast.success(t('ticket.replySent'));
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'),
      );
    },
  });

  const closeMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/ticket/close', {
          body: { id: ticketId },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['user', 'ticket', ticketId] });
      void queryClient.invalidateQueries({ queryKey: ['user', 'tickets'] });
      void queryClient.invalidateQueries({ queryKey: ['user', 'stat'] });
      toast.success(t('ticket.closedSuccess'));
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Close failed'),
      );
    },
  });

  const handleReply = (e: FormEvent) => {
    e.preventDefault();
    if (!replyText.trim()) return;
    replyMutation.mutate();
  };

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-3 min-w-0">
          <Button asChild variant="ghost" size="sm" icon={<ArrowLeft className="rtl:rotate-180" />}>
            <Link to="/tickets">
              <span>{t('common.back')}</span>
            </Link>
          </Button>
          {ticket && (
            <div className="min-w-0">
              <h1 className="truncate text-lg font-semibold text-foreground">{ticket.subject}</h1>
              <p className="text-xs text-secondary tabular-nums">
                #{ticket.id} · {t(`ticket.level.${ticket.level}`)} · {t(`ticket.status.${ticket.status}`)}
              </p>
            </div>
          )}
        </div>

        {ticket?.status === 0 && (
          <Button
            type="button"
            variant="danger"
            size="sm"
            icon={<Lock />}
            loading={closeMutation.isPending}
            onClick={() => closeMutation.mutate()}
          >
            <span>{t('ticket.closeTicket')}</span>
          </Button>
        )}
      </div>

      {ticketQuery.isLoading || !ticket ? (
        <Card className="rounded-2xl p-8 text-sm text-secondary">{t('common.loading')}</Card>
      ) : (
        <Card className="flex flex-col rounded-2xl">
          {/* Conversation Stream */}
          <div className="max-h-[62dvh] min-h-80 space-y-4 overflow-y-auto p-5 sm:p-6">
            {messages.length === 0 ? (
              <p className="py-8 text-center text-sm text-secondary">{t('common.empty')}</p>
            ) : (
              messages.map((msg) => (
                <div
                  key={msg.id}
                  className={cn(
                    'flex flex-col max-w-[85%] sm:max-w-[72%]',
                    msg.is_me ? 'ms-auto items-end' : 'me-auto items-start',
                  )}
                >
                  <div className="mb-1 flex items-center gap-2 text-xs text-muted tabular-nums">
                    <span className="font-medium text-secondary">
                      {msg.is_me ? t('ticket.me') : t('ticket.support')}
                    </span>
                    <span>{formatDateTime(msg.created_at)}</span>
                  </div>
                  <Glass variant="regular"
                    className={cn(
                      "rounded-2xl px-4 py-2.5 text-sm whitespace-pre-wrap break-words leading-relaxed",
                      msg.is_me
                        ? "bg-brand text-brand-fg rounded-br-md"
                        : "text-foreground rounded-bl-md",
                    )}
                  >
                    {msg.message}
                  </Glass>
                </div>
              ))
            )}
            <div ref={bottomRef} />
          </div>

          {/* Composer or Closed Notice */}
          <Glass variant="regular" className="rounded-b-2xl p-4">
            {ticket.status === 0 ? (
              <form onSubmit={handleReply} className="flex flex-col gap-3 sm:flex-row sm:items-end">
                <Textarea
                  rows={3}
                  required
                  value={replyText}
                  onChange={(e) => setReplyText(e.target.value)}
                  placeholder={t('ticket.messagePlaceholder')}
                  aria-label={t('ticket.messagePlaceholder')}
                  containerClassName="flex-1"
                />
                <Button
                  type="submit"
                  icon={<Send />}
                  loading={replyMutation.isPending}
                  disabled={!replyText.trim()}
                  className="sm:shrink-0"
                >
                  <span>{t('ticket.sendReply')}</span>
                </Button>
              </form>
            ) : (
              <p className="text-center text-xs text-secondary py-2">
                {t('ticket.closedBanner')}
              </p>
            )}
          </Glass>
        </Card>
      )}
    </div>
  );
}
