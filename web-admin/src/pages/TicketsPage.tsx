import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Lock, Send } from 'lucide-react';
import { type FormEvent, useEffect, useState } from 'react';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { SearchField, Select, Textarea } from '@/components/ui/input';
import { formatDateTime } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useToast } from '@/providers/toast';
import { Glass } from "glisse";


interface AdminTicketMessage {
  id: number;
  user_id: number;
  ticket_id: number;
  message: string;
  is_me: boolean;
  is_admin?: boolean;
  created_at: number | string;
  updated_at: number | string;
}

interface AdminTicketItem {
  id: number;
  user_id: number;
  subject: string;
  level: number;
  status: number;
  reply_status: number;
  last_reply_user_id?: number | null;
  user?: Schemas['AdminUserDto'] | null;
  created_at: number | string;
  updated_at: number | string;
}

export interface AdminTicketDetail extends AdminTicketItem {
  messages: AdminTicketMessage[];
}

function parseTicketPage(raw: unknown): {
  data: AdminTicketItem[];
  total: number;
} {
  if (typeof raw === 'object' && raw !== null && 'data' in raw) {
    const obj = raw as { data?: unknown; total?: unknown };
    if (Array.isArray(obj.data)) {
      return {
        data: obj.data as AdminTicketItem[],
        total: typeof obj.total === 'number' ? obj.total : obj.data.length,
      };
    }
  }
  return { data: [], total: 0 };
}

function isRecord(val: unknown): val is Record<string, unknown> {
  return typeof val === 'object' && val !== null && !Array.isArray(val);
}

export function parseTicketDetail(raw: unknown): AdminTicketDetail | null {
  if (!isRecord(raw)) return null;

  // Support both canonical flat `{ id, ..., messages }` and nested `{ ticket: { id, ... }, messages }`.
  const ticketSource = isRecord(raw.ticket) ? raw.ticket : raw;
  const messagesSource = Array.isArray(raw.messages)
    ? raw.messages
    : Array.isArray(ticketSource.messages)
      ? ticketSource.messages
      : Array.isArray(raw.message)
        ? raw.message
        : null;

  if (
    typeof ticketSource.id !== 'number' ||
    typeof ticketSource.user_id !== 'number' ||
    typeof ticketSource.subject !== 'string' ||
    typeof ticketSource.status !== 'number' ||
    messagesSource === null
  ) {
    return null;
  }

  return {
    ...(ticketSource as unknown as AdminTicketItem),
    messages: messagesSource as AdminTicketMessage[],
  };
}

export function TicketsPage() {
  const toast = useToast();
  const queryClient = useQueryClient();

  const [statusFilter, setStatusFilter] = useState<string>('0');
  const [emailSearch, setEmailSearch] = useState('');
  const [activeId, setActiveId] = useState<number | null>(null);
  const [replyText, setReplyText] = useState('');

  const listQuery = useQuery({
    queryKey: ['admin', 'tickets', statusFilter, emailSearch.trim()],
    queryFn: async () => {
      const raw = unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/ticket/fetch', {
          params: {
            path: adminPathParams(),
            query: {
              current: 1,
              page_size: 50,
              status: statusFilter === 'ALL' ? undefined : Number.parseInt(statusFilter, 10),
              email: emailSearch.trim() || undefined,
            },
          },
        }),
      );
      return parseTicketPage(raw);
    },
    refetchInterval: 10_000,
  });

  const tickets = listQuery.data?.data ?? [];

  useEffect(() => {
    if (tickets.length === 0) {
      setActiveId(null);
      return;
    }
    if (activeId === null || !tickets.some((t) => t.id === activeId)) {
      setActiveId(tickets[0]?.id ?? null);
    }
  }, [activeId, tickets]);

  const detailQuery = useQuery({
    queryKey: ['admin', 'ticket-detail', activeId],
    queryFn: async () => {
      if (activeId === null) return null;
      const raw = unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/ticket/fetch', {
          params: {
            path: adminPathParams(),
            query: { id: activeId },
          },
        }),
      );
      return parseTicketDetail(raw);
    },
    enabled: activeId !== null,
    refetchInterval: 5000,
  });

  const replyMutation = useMutation({
    mutationFn: async () => {
      if (activeId === null) throw new ApiRequestError('No ticket');
      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/ticket/reply', {
          params: { path: adminPathParams() },
          body: { id: activeId, message: replyText.trim() },
        }),
      );
    },
    onSuccess: () => {
      setReplyText('');
      void queryClient.invalidateQueries({ queryKey: ['admin', 'ticket-detail', activeId] });
      void queryClient.invalidateQueries({ queryKey: ['admin', 'tickets'] });
      toast.success('工单回复已发送');
    },
    onError: (err) => toast.error(err instanceof ApiRequestError ? err.message : '回复失败'),
  });

  const closeMutation = useMutation({
    mutationFn: async (id: number) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/ticket/close', {
          params: { path: adminPathParams() },
          body: { id },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'ticket-detail', activeId] });
      void queryClient.invalidateQueries({ queryKey: ['admin', 'tickets'] });
      toast.success('工单已结单');
    },
  });

  const handleReplySubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!replyText.trim()) return;
    replyMutation.mutate();
  };

  const detail = detailQuery.data;

  return (
    <div className="space-y-5">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-semibold text-foreground">客服工单回复台</h1>
          <p className="text-xs text-secondary">
            左侧队列自动轮询待回复工单，右侧实时呈现双向对话流与用户订阅摘要。
          </p>
        </div>

        <search className="grid min-w-0 grid-cols-[minmax(0,1fr)_7.5rem] items-center gap-2 sm:w-[22rem] sm:shrink-0">
          <div className="min-w-0">
            <SearchField
              aria-label="按用户邮箱筛选工单"
              name="ticket_email"
              enterKeyHint="search"
              placeholder="按用户邮箱筛选..."
              value={emailSearch}
              onValueChange={setEmailSearch}
            />
          </div>
          <Select
            aria-label="工单状态"
            value={statusFilter}
            onChange={(e) => setStatusFilter(e.target.value)}
          >
            <option value="0">处理中</option>
            <option value="1">已结单</option>
            <option value="ALL">全部工单</option>
          </Select>
        </search>
      </div>

      <div className="grid grid-cols-1 gap-5 lg:grid-cols-12">
        {/* Left Ticket Queue */}
        <Glass variant="regular" className="rounded-xl overflow-hidden lg:col-span-4">
          {tickets.length === 0 ? (
            <div className="p-8 text-center text-sm text-secondary">当前队列暂无工单</div>
          ) : (
            <div className="max-h-[70dvh] divide-y divide-border overflow-y-auto">
              {tickets.map((t) => {
                const selected = t.id === activeId;
                return (
                  <button
                    key={t.id}
                    type="button"
                    onClick={() => setActiveId(t.id)}
                    className={cn(
                      'flex w-full flex-col gap-1 p-3.5 text-left transition-colors duration-150 cursor-pointer',
                      selected ? 'bg-brand-soft' : 'hover:bg-subtle/40',
                    )}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-sm font-medium text-foreground">
                        {t.subject}
                      </span>
                      <span
                        className={cn(
                          'shrink-0 rounded px-1.5 py-0.5 text-[10px] font-medium',
                          t.status === 1
                            ? 'bg-subtle text-muted'
                            : t.reply_status === 0
                              ? 'bg-warning/15 text-warning'
                              : 'bg-success/15 text-success',
                        )}
                      >
                        {t.status === 1 ? '已结单' : t.reply_status === 0 ? '待客服回复' : '已回复'}
                      </span>
                    </div>
                    <div className="flex items-center justify-between text-xs text-secondary tabular-nums">
                      <span className="truncate">{t.user?.email ?? `User #${t.user_id}`}</span>
                      <span>{formatDateTime(t.updated_at).slice(5)}</span>
                    </div>
                  </button>
                );
              })}
            </div>
          )}
        </Glass>

        {/* Right Conversation Workbench */}
        <Glass variant="regular" className="flex flex-col rounded-xl overflow-hidden lg:col-span-8 min-h-112">
          {!detail ? (
            <div className="flex flex-1 items-center justify-center p-8 text-sm text-secondary">
              请在左侧选择一条工单开始处理
            </div>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border px-5 py-3.5">
                <div>
                  <h2 className="text-base font-semibold text-foreground">{detail.subject}</h2>
                  <p className="text-xs text-secondary tabular-nums">
                    #{detail.id} · 用户: {detail.user?.email ?? `#${detail.user_id}`}
                  </p>
                </div>

                {detail.status === 0 && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={closeMutation.isPending}
                    onClick={() => closeMutation.mutate(detail.id)}
                  >
                    <Lock className="h-3.5 w-3.5" />
                    <span>关闭工单</span>
                  </Button>
                )}
              </div>

              <div className="flex-1 max-h-[50dvh] space-y-4 overflow-y-auto p-5">
                {detail.messages.map((msg) => {
                  const isAdminReply =
                    typeof msg.is_admin === 'boolean'
                      ? msg.is_admin
                      : msg.user_id !== detail.user_id;
                  return (
                    <div
                      key={msg.id}
                      className={cn(
                        'flex flex-col max-w-[80%]',
                        isAdminReply ? 'ml-auto items-end' : 'mr-auto items-start',
                      )}
                    >
                      <div className="mb-1 flex items-center gap-2 text-xs text-muted tabular-nums">
                        <span>{isAdminReply ? '管理员' : '用户'}</span>
                        <span>{formatDateTime(msg.created_at)}</span>
                      </div>
                      <Glass variant="regular"
                        className={cn(
                          "rounded-xl px-4 py-2.5 text-sm whitespace-pre-wrap break-words leading-relaxed",
                          isAdminReply
                            ? "bg-brand text-brand-fg"
                            : "text-foreground",
                        )}
                      >
                        {msg.message}
                      </Glass>
                    </div>
                  );
                })}
              </div>

              {detail.status === 0 && (
                <form
                  onSubmit={handleReplySubmit}
                  className="border-t border-border bg-subtle/25 p-4 flex flex-col gap-3 sm:flex-row sm:items-end"
                >
                  <Textarea
                    rows={3}
                    placeholder="输入专业客服回复，按发送后立即通知用户..."
                    value={replyText}
                    onChange={(e) => setReplyText(e.target.value)}
                    className="flex-1"
                  />
                  <Button
                    type="submit"
                    disabled={!replyText.trim() || replyMutation.isPending}
                  >
                    <Send className="h-4 w-4" />
                    <span>发送回复</span>
                  </Button>
                </form>
              )}
            </>
          )}
        </Glass>
      </div>
    </div>
  );
}
