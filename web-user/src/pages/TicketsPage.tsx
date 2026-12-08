import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { ArrowRight, Plus } from 'lucide-react';
import { type FormEvent, useState } from 'react';
import { ApiRequestError, apiClient, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Card, SegmentedControl } from '@/components/ui/controls';
import { Modal } from '@/components/ui/dialog';
import { Input, Textarea } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { formatDateTime } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

const LEVELS = ['0', '1', '2'] as const;
type LevelValue = (typeof LEVELS)[number];

export function TicketsPage() {
  const { t } = useI18n();
  const toast = useToast();
  const queryClient = useQueryClient();

  const [createOpen, setCreateOpen] = useState(false);
  const [subject, setSubject] = useState('');
  const [level, setLevel] = useState<number>(0);
  const [message, setMessage] = useState('');

  const ticketsQuery = useQuery({
    queryKey: ['user', 'tickets'],
    queryFn: async () => {
      const res = unwrapEnvelope(await apiClient.GET('/api/v1/user/ticket/fetch'));
      return Array.isArray(res) ? res : [res];
    },
  });

  const createMutation = useMutation({
    mutationFn: async () =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/ticket/save', {
          body: {
            subject: subject.trim(),
            level,
            message: message.trim(),
          },
        }),
      ),
    onSuccess: () => {
      setCreateOpen(false);
      setSubject('');
      setLevel(0);
      setMessage('');
      void queryClient.invalidateQueries({ queryKey: ['user', 'tickets'] });
      void queryClient.invalidateQueries({ queryKey: ['user', 'stat'] });
      toast.success(t('ticket.createdSuccess'));
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'),
      );
    },
  });

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!subject.trim() || !message.trim()) return;
    createMutation.mutate();
  };

  const tickets = ticketsQuery.data ?? [];

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-end sm:justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight text-foreground">{t('ticket.title')}</h1>
          <p className="mt-1 text-sm text-secondary">{t('ticket.subtitle')}</p>
        </div>

        <Button type="button" icon={<Plus />} onClick={() => setCreateOpen(true)}>
          <span>{t('ticket.newTicket')}</span>
        </Button>
      </div>

      {ticketsQuery.isLoading ? (
        <Card className="rounded-2xl p-8 text-sm text-secondary">{t('common.loading')}</Card>
      ) : tickets.length === 0 ? (
        <Card className="rounded-2xl p-10 text-center text-sm text-secondary">
          {t('common.empty')}
        </Card>
      ) : (
        <Card className="rounded-2xl">
          <div className="overflow-x-auto rounded-[inherit]">
            <table className="w-full text-start text-sm">
              <thead>
                <tr className="border-b border-border bg-subtle/40 text-xs font-medium text-secondary">
                  <th className="px-4 py-3">#</th>
                  <th className="px-4 py-3">{t('ticket.subject')}</th>
                  <th className="px-4 py-3">{t('ticket.level')}</th>
                  <th className="px-4 py-3">{t('common.status')}</th>
                  <th className="px-4 py-3">{t('order.createdAt')}</th>
                  <th className="px-4 py-3 text-end">{t('common.actions')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border tabular-nums">
                {tickets.map((ticket) => (
                  <tr
                    key={ticket.id}
                    className="hover:bg-subtle/30 transition-colors duration-150"
                  >
                    <td className="px-4 py-3.5 font-mono text-xs text-secondary">#{ticket.id}</td>
                    <td className="px-4 py-3.5 font-medium text-foreground">{ticket.subject}</td>
                    <td className="px-4 py-3.5">
                      <span
                        className={cn(
                          'inline-flex rounded-md px-2 py-0.5 text-xs font-medium',
                          ticket.level === 2
                            ? 'bg-danger/15 text-danger'
                            : ticket.level === 1
                              ? 'bg-warning/15 text-warning'
                              : 'bg-subtle text-secondary',
                        )}
                      >
                        {t(`ticket.level.${ticket.level}`)}
                      </span>
                    </td>
                    <td className="px-4 py-3.5">
                      <span
                        className={cn(
                          'inline-flex rounded-md px-2 py-0.5 text-xs font-medium',
                          ticket.status === 1
                            ? 'bg-subtle text-muted'
                            : ticket.reply_status === 1
                              ? 'bg-success/15 text-success'
                              : 'bg-brand-soft text-brand',
                        )}
                      >
                        {ticket.status === 1
                          ? t('ticket.status.1')
                          : t(`ticket.replyStatus.${ticket.reply_status}`)}
                      </span>
                    </td>
                    <td className="px-4 py-3.5 text-xs text-secondary">
                      {formatDateTime(ticket.updated_at)}
                    </td>
                    <td className="px-4 py-3.5 text-end">
                      <Button asChild variant="outline" size="sm">
                        <Link
                          to="/tickets/$ticketId"
                          params={{ ticketId: String(ticket.id) }}
                        >
                          <span>{t('dash.viewNotice')}</span>
                          <ArrowRight className="rtl:rotate-180" />
                        </Link>
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Card>
      )}

      {/* Create Ticket Modal */}
      <Modal
        open={createOpen}
        onOpenChange={setCreateOpen}
        width="lg"
        title={t('ticket.newTicket')}
        footer={
          <>
            <Button type="button" variant="outline" onClick={() => setCreateOpen(false)}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" form="ticket-create-form" loading={createMutation.isPending}>
              {t('common.submit')}
            </Button>
          </>
        }
      >
        <p className="text-sm text-secondary">{t('ticket.subtitle')}</p>

        <form id="ticket-create-form" onSubmit={handleSubmit} className="mt-4 space-y-4">
          <div className="space-y-1.5">
            <Label htmlFor="ticket-subject">{t('ticket.subject')}</Label>
            <Input
              id="ticket-subject"
              required
              value={subject}
              onValueChange={setSubject}
              placeholder={t('ticket.subject')}
            />
          </div>

          <div className="space-y-1.5">
            <Label id="ticket-level-label">{t('ticket.level')}</Label>
            <SegmentedControl<LevelValue>
              aria-labelledby="ticket-level-label"
              className="xb-field"
              items={LEVELS.map((lvl) => ({ value: lvl, label: t(`ticket.level.${lvl}`) }))}
              value={String(level) as LevelValue}
              onValueChange={(next) => setLevel(Number(next))}
            />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="ticket-msg">{t('common.submit')}</Label>
            <Textarea
              id="ticket-msg"
              rows={4}
              required
              value={message}
              onChange={(e) => setMessage(e.target.value)}
              placeholder={t('ticket.messagePlaceholder')}
            />
          </div>
        </form>
      </Modal>
    </div>
  );
}
