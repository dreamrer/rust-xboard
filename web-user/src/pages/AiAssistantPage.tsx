import {
  Button, Dialog, Glass, Modal, Progress, ScrollArea, Sidebar, SidebarContent, SidebarFooter,
  SidebarGroup, SidebarGroupContent, SidebarGroupLabel, SidebarHeader,
  SidebarMenu, SidebarMenuAction, SidebarMenuButton, SidebarMenuItem, SidebarProvider,
  SidebarTrigger, Spinner, Toolbar, ToolbarTitle, useSidebar,
} from 'glisse';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowUp,
  Check,
  Copy,
  MessageSquarePlus,
  SlidersHorizontal,
  Square,
  Trash2,
} from 'lucide-react';
import { useEffect, useId, useRef, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import {
  REASONING_EFFORT_LABELS,
  REASONING_EFFORT_LEVELS,
  ReasoningEffortSlider,
  type ReasoningEffort,
} from '@/components/ai/ReasoningEffortSlider';
import { ThinkingDisclosure } from '@/components/ai/ThinkingDisclosure';
import {
  applyStreamDelta,
  applyStreamDone,
  applyStreamError,
  applyStreamInterrupted,
  applyStreamNetworkFailure,
  applyStreamThinking,
  isRetryableAiError,
  prepareRetryMessages,
  streamAiMessage,
} from '@/lib/ai-stream';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

type AiSession = Schemas['AiSessionDto'];
type AiMessage = Schemas['AiMessageDto'];

const EFFORT_STORAGE_KEY = 'xboard_ai_reasoning_effort';

function readStoredEffort(): ReasoningEffort {
  try {
    const raw = window.localStorage.getItem(EFFORT_STORAGE_KEY);
    if (raw === 'low' || raw === 'medium' || raw === 'high') {
      return raw;
    }
  } catch {
    // Ignore storage unavailability in restricted browser contexts.
  }
  return 'high';
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : 'AI 请求失败，请稍后重试';
}

/** Original minimal Ins-tech geometric prism-ring AI emblem (no third-party brand mark). */
function AiPrismMark({ className, pulsing = false }: { className?: string; pulsing?: boolean }) {
  const gradId = useId();
  return (
    <span
      aria-hidden="true"
      className={cn(
        'inline-flex items-center justify-center rounded-2xl border border-[var(--ai-border)] bg-[var(--ai-surface)] shadow-[0_4px_16px_-6px_rgba(99,102,241,0.35)]',
        pulsing && 'animate-pulse',
        className,
      )}
    >
      <svg viewBox="0 0 24 24" fill="none" className="h-[58%] w-[58%]">
        <defs>
          <linearGradient id={gradId} x1="3" y1="3" x2="21" y2="21" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#6366f1" />
            <stop offset="55%" stopColor="#8b5cf6" />
            <stop offset="100%" stopColor="#38bdf8" />
          </linearGradient>
        </defs>
        <rect
          x="4.5"
          y="4.5"
          width="15"
          height="15"
          rx="4.5"
          stroke={`url(#${gradId})`}
          strokeWidth="1.75"
        />
        <circle cx="12" cy="12" r="3.1" fill={`url(#${gradId})`} />
      </svg>
    </span>
  );
}

function EffortStrengthBars({ effort }: { effort: ReasoningEffort }) {
  const activeCount = REASONING_EFFORT_LEVELS.indexOf(effort) + 1;
  return (
    <span className="inline-flex items-end gap-[2px]" aria-hidden="true">
      {[1, 2, 3].map((step) => (
        <span
          key={step}
          style={{ height: `${5 + step * 3}px` }}
          className={cn(
            'w-[2.5px] rounded-full transition-colors duration-150',
            step <= activeCount
              ? 'bg-[var(--ai-accent)]'
              : 'bg-[var(--ai-border)]',
          )}
        />
      ))}
    </span>
  );
}

export function AiAssistantPage() {
  return (
    <SidebarProvider
      shortcut={false}
      className="xb-ai-stage xb-ai-workspace relative isolate h-[calc(100dvh-4rem)] w-full overflow-hidden text-[var(--ai-fg)]"
    >
      <AiChat />
    </SidebarProvider>
  );
}

function AiChat() {
  const { open: sidebarOpen, isMobile, setOpenMobile } = useSidebar();
  const { t } = useI18n();
  const toast = useToast();
  const queryClient = useQueryClient();

  const [activeId, setActiveId] = useState<string | null>(null);
  const [messages, setMessages] = useState<AiMessage[]>([]);
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [retryRequest, setRetryRequest] = useState<Schemas['AiSendRequest'] | null>(null);
  const [statusText, setStatusText] = useState('');
  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffort>(readStoredEffort);
  const [effortPopoverOpen, setEffortPopoverOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<number | null>(null);

  const abortRef = useRef<AbortController | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const activeAssistantRef = useRef<number | null>(null);
  const requestSeqRef = useRef(0);

  const configQuery = useQuery({
    queryKey: ['user', 'ai', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/ai/config')),
    refetchInterval: sending ? false : 60_000,
  });
  const sessionsQuery = useQuery({
    queryKey: ['user', 'ai', 'sessions'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/ai/session/fetch')),
    enabled: configQuery.data?.enabled === true,
  });
  const messagesQuery = useQuery({
    queryKey: ['user', 'ai', 'messages', activeId],
    queryFn: async () =>
      unwrapEnvelope(
        await apiClient.GET('/api/v1/user/ai/message/fetch', {
          params: { query: { session_id: activeId! } },
        }),
      ),
    enabled: activeId !== null && !sending,
  });

  const updateEffort = (next: ReasoningEffort) => {
    setReasoningEffort(next);
    try {
      window.localStorage.setItem(EFFORT_STORAGE_KEY, next);
    } catch {
      // Ignore storage quota/privacy mode errors.
    }
  };

  useEffect(() => {
    const sessions = sessionsQuery.data ?? [];
    if (activeId && !sessions.some((session) => session.id === activeId) && !sending) {
      setActiveId(sessions[0]?.id ?? null);
    }
  }, [activeId, sending, sessionsQuery.data]);

  useEffect(() => {
    if (messagesQuery.data && !sending && retryRequest === null) {
      setMessages(messagesQuery.data);
    }
  }, [messagesQuery.data, sending, retryRequest]);

  useEffect(() => {
    if (messages.length > 0) {
      endRef.current?.scrollIntoView({ block: 'end', behavior: 'auto' });
    }
  }, [messages]);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = '0px';
    el.style.height = `${Math.min(200, Math.max(52, el.scrollHeight))}px`;
  }, [draft, messages.length]);

  useEffect(
    () => () => {
      requestSeqRef.current += 1;
      abortRef.current?.abort();
    },
    [],
  );

  const invalidateAi = async (targetSessionId?: string | null) => {
    const sid = targetSessionId ?? activeId;
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'sessions'] }),
      queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'config'] }),
      ...(sid ? [queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'messages', sid] })] : []),
    ]);
  };

  const createSession = async (): Promise<AiSession> => {
    requestSeqRef.current += 1;
    abortRef.current?.abort();
    const session = unwrapEnvelope(
      await apiClient.POST('/api/v1/user/ai/session/create', { body: { title: null } }),
    );
    setActiveId(session.id);
    activeAssistantRef.current = null;
    setRetryRequest(null);
    setSendError(null);
    setMessages([]);
    setOpenMobile(false);
    await queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'sessions'] });
    return session;
  };

  const createMutation = useMutation({
    mutationFn: createSession,
    onError: (error) => toast.error(errorMessage(error)),
  });

  const deleteMutation = useMutation({
    mutationFn: async (sessionId: string) =>
      unwrapEnvelope(
        await apiClient.POST('/api/v1/user/ai/session/delete', { body: { session_id: sessionId } }),
      ),
    onSuccess: async (_deleted, deletedSessionId) => {
      requestSeqRef.current += 1;
      setRetryRequest(null);
      setSendError(null);
      if (deletedSessionId === activeId) {
        setActiveId(null);
        setMessages([]);
      }
      toast.success(t('ai.deleted'));
      await invalidateAi(deletedSessionId);
    },
    onError: (error) => toast.error(errorMessage(error)),
  });

  const executeRequest = async (request: Schemas['AiSendRequest']) => {
    if (sending) return;
    const seq = ++requestSeqRef.current;
    setSending(true);
    setSendError(null);
    setRetryRequest(null);
    setEffortPopoverOpen(false);
    setStatusText(t('ai.generating'));
    const controller = new AbortController();
    abortRef.current = controller;
    let receivedEvent = false;
    let shouldRefreshMessages = true;
    try {
      await streamAiMessage(
        request,
        {
          onThinking: (messageId, content) => {
            if (requestSeqRef.current !== seq) return;
            receivedEvent = true;
            const prevId = activeAssistantRef.current;
            activeAssistantRef.current = messageId;
            setMessages((current) => applyStreamThinking(current, prevId, messageId, content));
          },
          onDelta: (messageId, content) => {
            if (requestSeqRef.current !== seq) return;
            receivedEvent = true;
            const prevId = activeAssistantRef.current;
            activeAssistantRef.current = messageId;
            setMessages((current) => applyStreamDelta(current, prevId, messageId, content));
          },
          onDone: (event) => {
            if (requestSeqRef.current !== seq) return;
            receivedEvent = true;
            const prevId = activeAssistantRef.current;
            activeAssistantRef.current = event.message_id;
            setRetryRequest(null);
            setMessages((current) => applyStreamDone(current, prevId, event));
            setStatusText(t('ai.completed'));
          },
          onError: (event) => {
            if (requestSeqRef.current !== seq) return;
            receivedEvent = true;
            const prevId = activeAssistantRef.current;
            if (event.message_id !== null && event.message_id !== undefined) {
              activeAssistantRef.current = event.message_id;
            }
            setRetryRequest(null);
            setSendError(event.message);
            setStatusText(event.message);
            setMessages((current) => applyStreamError(current, prevId, event));
          },
        },
        controller.signal,
      );
    } catch (error) {
      if (requestSeqRef.current !== seq) return;
      const targetId = activeAssistantRef.current;
      if (error instanceof DOMException && error.name === 'AbortError') {
        setRetryRequest(null);
        setStatusText(t('ai.stopped'));
        setMessages((current) => applyStreamInterrupted(current, targetId));
      } else {
        const msg = errorMessage(error);
        setSendError(msg);
        setStatusText(msg);
        setMessages((current) => applyStreamNetworkFailure(current, targetId));
        if (!receivedEvent && isRetryableAiError(error)) {
          setRetryRequest(request);
          shouldRefreshMessages = false;
        }
      }
    } finally {
      if (requestSeqRef.current === seq) {
        setSending(false);
        abortRef.current = null;
        if (shouldRefreshMessages) {
          await invalidateAi(request.session_id);
        } else {
          await Promise.all([
            queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'sessions'] }),
            queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'config'] }),
          ]);
        }
      }
    }
  };

  const submitQuestion = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const content = draft.trim();
    if (!content || sending || createMutation.isPending) return;
    let sessionId = activeId;
    if (!sessionId) {
      try {
        const created = await createMutation.mutateAsync();
        sessionId = created.id;
      } catch {
        return;
      }
    }
    const now = Math.floor(Date.now() / 1000);
    const localUserId = -Date.now();
    const localAssistantId = localUserId - 1;
    activeAssistantRef.current = localAssistantId;
    setMessages((current) => [
      ...current,
      {
        id: localUserId,
        session_id: sessionId,
        role: 'user',
        content,
        status: 'completed',
        created_at: now,
        usage_estimated: false,
        context_truncated: false,
      },
      {
        id: localAssistantId,
        session_id: sessionId,
        role: 'assistant',
        content: '',
        reasoning_content: null,
        status: 'streaming',
        created_at: now,
        usage_estimated: false,
        context_truncated: false,
      },
    ]);
    setDraft('');
    const request: Schemas['AiSendRequest'] = {
      session_id: sessionId,
      content,
      client_request_id: crypto.randomUUID(),
      reasoning_effort: reasoningEffort,
    };
    await executeRequest(request);
  };

  const startFreshDraft = () => {
    requestSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
    activeAssistantRef.current = null;
    setRetryRequest(null);
    setSending(false);
    setSendError(null);
    setStatusText('');
    setActiveId(null);
    setMessages([]);
    setOpenMobile(false);
    textareaRef.current?.focus();
  };

  const selectSession = (sessionId: string) => {
    if (sessionId === activeId) {
      setOpenMobile(false);
      return;
    }
    requestSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
    activeAssistantRef.current = null;
    setRetryRequest(null);
    setSending(false);
    setSendError(null);
    setStatusText('');
    setMessages([]);
    setActiveId(sessionId);
    setOpenMobile(false);
  };

  const handleCopy = async (message: AiMessage) => {
    try {
      await navigator.clipboard.writeText(message.content);
      setCopiedId(message.id);
      window.setTimeout(() => {
        setCopiedId((current) => (current === message.id ? null : current));
      }, 1_600);
    } catch {
      toast.error('复制失败');
    }
  };

  if (configQuery.isLoading) {
    return (
      <div className="xb-ai-stage xb-ai-canvas flex h-[calc(100dvh-4rem)] w-full items-center justify-center text-sm text-[var(--ai-muted)]">
        <Spinner size="sm" className="me-2" />
        {t('common.loading')}
      </div>
    );
  }

  if (!configQuery.data?.enabled) {
    return (
      <section className="xb-ai-stage xb-ai-canvas flex h-[calc(100dvh-4rem)] w-full flex-col items-center justify-center px-6 text-center text-[var(--ai-fg)]">
        <AiPrismMark className="mb-4 h-11 w-11" />
        <h1 className="font-[var(--font-display)] text-2xl font-semibold tracking-[-0.03em]">
          {t('nav.ai')}
        </h1>
        <p className="mt-2.5 max-w-md text-sm leading-6 text-[var(--ai-secondary)]">
          {t('ai.disabled')}
        </p>
      </section>
    );
  }

  const quota = configQuery.data;
  const sessions = sessionsQuery.data ?? [];
  const activeSession = sessions.find((session) => session.id === activeId);
  const isWelcomeView = messages.length === 0 && !messagesQuery.isLoading;
  const activeModel = activeSession?.model ?? quota.model ?? '';
  const quotaRatio =
    quota.daily_token_quota > 0
      ? Math.min(100, Math.round((quota.used_tokens / quota.daily_token_quota) * 100))
      : 0;
  const requestRatio =
    quota.daily_request_quota > 0
      ? Math.min(100, Math.round((quota.used_requests / quota.daily_request_quota) * 100))
      : 0;

  const requestQuotaLabel = t('ai.dailyRequests', {
    used: quota.used_requests.toLocaleString(),
    total: quota.daily_request_quota.toLocaleString(),
  });
  const tokenQuotaLabel = t('ai.quota', {
    used: quota.used_tokens.toLocaleString(),
    total: quota.daily_token_quota.toLocaleString(),
  });

  const renderComposer = (showPopoverTrigger: boolean) => (
    <div className="w-full">
      {sendError && (
        <div
          className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-2xl border border-danger/25 bg-danger/10 px-4 py-2.5 text-[14px] text-danger"
          role="alert"
        >
          <span>{sendError}</span>
          {retryRequest && (
            <Button
              type="button"
              size="sm"
              onClick={() => {
                const request = retryRequest;
                const nowSecs = Math.floor(Date.now() / 1000);
                const prepared = prepareRetryMessages(
                  messages,
                  request,
                  activeAssistantRef.current,
                  nowSecs,
                );
                activeAssistantRef.current = prepared.assistantId;
                setMessages(prepared.messages);
                void executeRequest(request);
              }}
            >
              {t('ai.retry')}
            </Button>
          )}
        </div>
      )}

      <div className="relative isolate">
        <Glass aria-hidden="true" variant="regular" className="xb-ai-composer-glass" />
        <form
          action="/api/v1/user/ai/message/send"
          method="post"
          onSubmit={(event) => void submitQuestion(event)}
          aria-labelledby="ai-input-label"
          className="relative rounded-3xl px-4 pt-3.5 pb-3 focus-within:outline-2 focus-within:outline-[var(--ai-accent)]"
        >
          <label id="ai-input-label" htmlFor="ai-question" className="sr-only">
            {t('ai.inputLabel')}
          </label>
          <textarea
            ref={textareaRef}
            id="ai-question"
            name="content"
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing || event.keyCode === 229) return;
              if (event.key === 'Enter' && !event.shiftKey) {
                event.preventDefault();
                if (sending || createMutation.isPending) return;
                event.currentTarget.form?.requestSubmit();
              }
            }}
            required
            maxLength={16_000}
            rows={1}
            placeholder={t('ai.inputPlaceholder')}
            className="block max-h-[200px] min-h-[52px] w-full resize-none bg-transparent text-[15px] leading-6 text-[var(--ai-fg)] placeholder:text-[var(--ai-muted)] focus:outline-none"
          />

          <div className="mt-2.5 flex items-center justify-between gap-3 pt-1">
            <div className="relative flex min-w-0 items-center gap-2.5">
              {showPopoverTrigger ? (
                <Button
                  type="button"
                  size="sm"
                  icon={<SlidersHorizontal />}
                  onClick={() => setEffortPopoverOpen(true)}
                  aria-label={`${t('ai.reasoningEffort')} · ${REASONING_EFFORT_LABELS[reasoningEffort]}`}
                  aria-haspopup="dialog"
                  aria-expanded={effortPopoverOpen}
                >
                  {REASONING_EFFORT_LABELS[reasoningEffort]}
                </Button>
              ) : (
                <span className="inline-flex items-center gap-2 text-[13px] text-[var(--ai-muted)]">
                  <EffortStrengthBars effort={reasoningEffort} />
                  <span>
                    {t('ai.reasoningEffort')} ·{' '}
                    <strong className="font-semibold text-[var(--ai-accent)]">
                      {REASONING_EFFORT_LABELS[reasoningEffort]}
                    </strong>
                  </span>
                </span>
              )}

              {activeModel && (
                <span className="hidden truncate text-[13px] text-[var(--ai-muted)] sm:inline">
                  {activeModel}
                </span>
              )}
            </div>

            <div className="flex shrink-0 items-center gap-2">
              {sending ? (
                <Button
                  type="button"
                  icon={<Square fill="currentColor" />}
                  onClick={() => abortRef.current?.abort()}
                  aria-label={t('ai.stop')}
                />
              ) : (
                <Button
                  type="submit"
                  variant="filled"
                  icon={<ArrowUp />}
                  loading={createMutation.isPending}
                  disabled={!draft.trim()}
                  aria-label={t('ai.send')}
                />
              )}
            </div>
          </div>
        </form>
      </div>
    </div>
  );

  return (
    <>
      <Sidebar aria-label={t('ai.recentChats')} value={activeId} onValueChange={selectSession}>
        <SidebarHeader>
          <Button type="button" icon={<MessageSquarePlus />} onClick={startFreshDraft} disabled={sending}>
            {t('ai.newSession')}
          </Button>
        </SidebarHeader>
        <SidebarContent>
          <SidebarGroup>
            <SidebarGroupLabel>{t('ai.recentChats')}</SidebarGroupLabel>
            <SidebarGroupContent>
              <SidebarMenu>
                {sessions.map((session) => (
                  <SidebarMenuItem key={session.id}>
                    <SidebarMenuButton type="button" value={session.id}>
                      <span className="truncate">{session.title}</span>
                    </SidebarMenuButton>
                    <SidebarMenuAction
                      type="button"
                      onClick={() => setDeleteTarget(session.id)}
                      disabled={sending || deleteMutation.isPending}
                      aria-label={t('ai.deleteSession')}
                    >
                      <Trash2 />
                    </SidebarMenuAction>
                  </SidebarMenuItem>
                ))}
              </SidebarMenu>
              {sessions.length === 0 && (
                <p className="px-3 py-4 text-sm text-[var(--ai-muted)]">{t('ai.noSessions')}</p>
              )}
            </SidebarGroupContent>
          </SidebarGroup>
        </SidebarContent>
        <SidebarFooter className="gap-3 text-xs tabular-nums text-[var(--ai-secondary)]">
          <div className="grid gap-1.5">
            <span>{requestQuotaLabel}</span>
            <Progress aria-label={requestQuotaLabel} value={requestRatio} max={100} />
          </div>
          <div className="grid gap-1.5">
            <span>{tokenQuotaLabel}</span>
            <Progress aria-label={tokenQuotaLabel} value={quotaRatio} max={100} />
          </div>
        </SidebarFooter>
      </Sidebar>

      <section className="lg-sidebar-inset min-h-0" aria-label={t('nav.ai')}>
        <Toolbar
          className="shrink-0 px-4 py-2 sm:px-6"
          aria-label={t('nav.ai')}
          items={[
            <SidebarTrigger key="sidebar" aria-label={t('ai.toggleSidebar')} />,
            (isMobile || !sidebarOpen) ? (
              <Button
                key="new"
                type="button"
                icon={<MessageSquarePlus />}
                onClick={startFreshDraft}
                disabled={sending}
                aria-label={t('ai.newSession')}
              />
            ) : null,
            activeSession ? <ToolbarTitle key="title" title={activeSession.title} /> : null,
            'spacer',
            activeId ? (
              <Button
                key="delete"
                type="button"
                destructive
                icon={<Trash2 />}
                disabled={sending || deleteMutation.isPending}
                onClick={() => setDeleteTarget(activeId)}
                aria-label={t('ai.deleteSession')}
              />
            ) : null,
          ]}
        />

        {isWelcomeView ? (
          <div className="flex flex-1 flex-col items-center justify-center overflow-y-auto px-4 pb-10 sm:px-6">
            <div className="flex w-full max-w-[44rem] flex-col items-center">
              <div className="mb-7 flex flex-col items-center gap-3.5 text-center">
                <AiPrismMark className="h-12 w-12 shrink-0" />
                <h1 className="font-[var(--font-display)] text-[clamp(1.75rem,3.1vw,2.35rem)] font-semibold leading-tight tracking-[-0.03em] text-[var(--ai-fg)]">
                  {t('ai.emptyTitle')}
                </h1>
              </div>

              {renderComposer(false)}

              <div className="mt-5 w-full max-w-[356px]">
                <ReasoningEffortSlider
                  value={reasoningEffort}
                  onChange={updateEffort}
                  label={t('ai.reasoningEffort')}
                  disabled={sending}
                />
              </div>

              <p className="mt-5 max-w-lg text-center text-[13px] leading-6 text-[var(--ai-muted)]">
                {t('ai.emptyHint')}
              </p>
            </div>
          </div>
        ) : (
          <>
            <ScrollArea role="region" aria-label={t('ai.messages')} tabIndex={0}>
              <div className="mx-auto w-full max-w-[47rem] space-y-7 px-4 pt-3 pb-8 sm:px-6">
                {messagesQuery.isLoading && messages.length === 0 && (
                  <div className="flex justify-center py-12 text-[14px] text-[var(--ai-muted)]">
                    <Spinner aria-label={t('common.loading')} />
                  </div>
                )}

                {messages.map((message) => {
                  const isUser = message.role === 'user';
                  const isStreamingMsg = message.status === 'streaming';
                  const isThinkingNow =
                    !isUser &&
                    isStreamingMsg &&
                    !message.content &&
                    Boolean(message.reasoning_content);

                  if (isUser) {
                    return (
                      <article key={message.id} className="flex justify-end">
                        <div className="max-w-[85%] rounded-[22px] border border-[var(--ai-user-border)] bg-[var(--ai-user-bubble)] px-4.5 py-3 text-[15px] leading-[1.65] text-[var(--ai-fg)] sm:max-w-[78%]">
                          <p className="whitespace-pre-wrap break-words">{message.content}</p>
                        </div>
                      </article>
                    );
                  }

                  return (
                    <article key={message.id} className="flex items-start gap-3.5">
                      <AiPrismMark
                        className="mt-0.5 h-8 w-8 shrink-0 rounded-xl"
                        pulsing={isStreamingMsg}
                      />
                      <div className="min-w-0 flex-1">
                        <ThinkingDisclosure
                          content={message.reasoning_content ?? ''}
                          isStreaming={isThinkingNow}
                          thinkingLabel={t('ai.thinking')}
                          thoughtLabel={t('ai.thoughtProcess')}
                        />

                        {message.content ? (
                          <div className="xb-ai-markdown">
                            <ReactMarkdown remarkPlugins={[remarkGfm]}>
                              {message.content}
                            </ReactMarkdown>
                          </div>
                        ) : isStreamingMsg && !message.reasoning_content ? (
                          <div className="flex items-center gap-2 py-1 text-[14px] text-[var(--ai-muted)]">
                            <Spinner size="sm" aria-hidden="true" />
                            <span>{t('ai.generating')}</span>
                          </div>
                        ) : null}

                        {!isStreamingMsg && message.content && (
                          <div className="mt-2.5 flex flex-wrap items-center gap-3 text-[13px] text-[var(--ai-muted)]">
                            <Button
                              type="button"
                              size="sm"
                              icon={copiedId === message.id ? <Check /> : <Copy />}
                              onClick={() => void handleCopy(message)}
                            >
                              {copiedId === message.id ? t('ai.copied') : t('ai.copy')}
                            </Button>

                            {(message.prompt_tokens != null ||
                              message.completion_tokens != null) && (
                              <span className="tabular-nums">
                                {(
                                  (message.prompt_tokens ?? 0) +
                                  (message.completion_tokens ?? 0)
                                ).toLocaleString()}{' '}
                                tokens{message.usage_estimated ? ' (~)' : ''}
                              </span>
                            )}

                            {message.context_truncated && <span>{t('ai.truncated')}</span>}
                          </div>
                        )}

                        {message.error_code && (
                          <p className="mt-2 text-[13px] text-danger">{message.error_code}</p>
                        )}
                      </div>
                    </article>
                  );
                })}
                <div ref={endRef} />
              </div>
            </ScrollArea>

            <div className="shrink-0 px-4 pt-2 pb-4 sm:px-6">
              <div className="mx-auto w-full max-w-[44rem]">
                {renderComposer(true)}
                <p className="mt-2 text-center text-[13px] text-[var(--ai-muted)]">
                  {t('ai.keyboardHint')}
                </p>
              </div>
            </div>
          </>
        )}

        <p className="sr-only" role="status" aria-live="polite">
          {statusText}
        </p>
      </section>

      <Modal open={effortPopoverOpen} onOpenChange={setEffortPopoverOpen} title={t('ai.reasoningEffort')}>
        <Modal.Body>
          <ReasoningEffortSlider
            value={reasoningEffort}
            onChange={updateEffort}
            label={t('ai.reasoningEffort')}
            disabled={sending}
          />
        </Modal.Body>
      </Modal>

      <Dialog
        open={deleteTarget !== null}
        onOpenChange={(open) => { if (!open) setDeleteTarget(null); }}
        title={t('ai.deleteSession')}
        description={t('ai.deleteConfirm')}
        actions={(
          <>
            <Button type="button" autoFocus onClick={() => setDeleteTarget(null)}>{t('common.cancel')}</Button>
            <Button
              type="button"
              destructive
              loading={deleteMutation.isPending}
              onClick={() => {
                if (!deleteTarget) return;
                deleteMutation.mutate(deleteTarget, {
                  onSuccess: () => setDeleteTarget((target) => target === deleteTarget ? null : target),
                });
              }}
            >
              {t('common.confirm')}
            </Button>
          </>
        )}
      />
    </>
  );
}
