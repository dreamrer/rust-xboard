import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Bot, Loader2, Plus, Send, Square, Trash2, User } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/input';
import { streamAiMessage } from '@/lib/ai-stream';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

type AiSession = Schemas['AiSessionDto'];
type AiMessage = Schemas['AiMessageDto'];

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : 'AI 请求失败，请稍后重试';
}

export function AiAssistantPage() {
  const { t } = useI18n();
  const toast = useToast();
  const queryClient = useQueryClient();
  const [activeId, setActiveId] = useState<string | null>(null);
  const [messages, setMessages] = useState<AiMessage[]>([]);
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [statusText, setStatusText] = useState('');
  const abortRef = useRef<AbortController | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const retryRef = useRef<Schemas['AiSendRequest'] | null>(null);
  const activeAssistantRef = useRef<number | null>(null);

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

  useEffect(() => {
    const sessions = sessionsQuery.data ?? [];
    if (activeId && !sessions.some((session) => session.id === activeId) && !sending) {
      setActiveId(sessions[0]?.id ?? null);
    } else if (!activeId && sessions.length > 0) {
      setActiveId(sessions[0].id);
    }
  }, [activeId, sending, sessionsQuery.data]);

  useEffect(() => {
    if (messagesQuery.data) setMessages(messagesQuery.data);
  }, [messagesQuery.data]);

  useEffect(() => {
    endRef.current?.scrollIntoView({ block: 'end', behavior: 'auto' });
  }, [messages]);

  useEffect(() => () => abortRef.current?.abort(), []);

  const invalidateAi = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'sessions'] }),
      queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'config'] }),
      queryClient.invalidateQueries({ queryKey: ['user', 'ai', 'messages', activeId] }),
    ]);
  };

  const createSession = async (): Promise<AiSession> => {
    const session = unwrapEnvelope(
      await apiClient.POST('/api/v1/user/ai/session/create', { body: { title: null } }),
    );
    setActiveId(session.id);
    activeAssistantRef.current = null;
    retryRef.current = null;
    setMessages([]);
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
    onSuccess: async () => {
      setActiveId(null);
      setMessages([]);
      toast.success(t('ai.deleted'));
      await invalidateAi();
    },
    onError: (error) => toast.error(errorMessage(error)),
  });

  const executeRequest = async (request: Schemas['AiSendRequest']) => {
    if (sending) return;
    setSending(true);
    setSendError(null);
    setStatusText(t('ai.generating'));
    const controller = new AbortController();
    abortRef.current = controller;
    let receivedEvent = false;
    try {
      await streamAiMessage(
        request,
        {
          onDelta: (messageId, content) => {
            receivedEvent = true;
            activeAssistantRef.current = messageId;
            setMessages((current) => current.map((message) =>
              message.id === activeAssistantRef.current && message.status === 'streaming'
                ? { ...message, id: messageId, content: `${message.content}${content}` }
                : message,
            ));
          },
          onDone: (event) => {
            receivedEvent = true;
            activeAssistantRef.current = event.message_id;
            retryRef.current = null;
            setMessages((current) => current.map((message) =>
              message.id === event.message_id || (message.id === activeAssistantRef.current && message.status === 'streaming')
                ? {
                    ...message,
                    id: event.message_id,
                    status: 'completed',
                    prompt_tokens: event.usage.prompt_tokens,
                    completion_tokens: event.usage.completion_tokens,
                    usage_estimated: event.usage_estimated,
                    context_truncated: event.context_truncated,
                  }
                : message,
            ));
            setStatusText(t('ai.completed'));
          },
          onError: (event) => {
            receivedEvent = true;
            if (event.message_id !== null && event.message_id !== undefined) {
              activeAssistantRef.current = event.message_id;
            }
            retryRef.current = null;
            setSendError(event.message);
            setStatusText(event.message);
            setMessages((current) => current.map((message) =>
              message.id === activeAssistantRef.current && message.status === 'streaming'
                ? { ...message, id: event.message_id ?? message.id, status: 'failed', error_code: event.code }
                : message,
            ));
          },
        },
        controller.signal,
      );
    } catch (error) {
      if (error instanceof DOMException && error.name === 'AbortError') {
        retryRef.current = null;
        setStatusText(t('ai.stopped'));
        setMessages((current) => current.map((message) =>
          message.id === activeAssistantRef.current && message.status === 'streaming'
            ? { ...message, status: 'interrupted' }
            : message,
        ));
      } else {
        setSendError(errorMessage(error));
        setStatusText(errorMessage(error));
        setMessages((current) => current.map((message) =>
          message.id === activeAssistantRef.current && message.status === 'streaming'
            ? { ...message, status: 'failed', error_code: 'network_error' }
            : message,
        ));
        if (!receivedEvent) retryRef.current = request;
      }
    } finally {
      setSending(false);
      abortRef.current = null;
      await invalidateAi();
    }
  };

  const submitQuestion = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const content = draft.trim();
    if (!content || sending) return;
    const session = activeId ? { id: activeId } : await createSession();
    const now = Math.floor(Date.now() / 1000);
    const localUserId = -Date.now();
    const localAssistantId = localUserId - 1;
    activeAssistantRef.current = localAssistantId;
    setMessages((current) => [
      ...current,
      {
        id: localUserId,
        session_id: session.id,
        role: 'user',
        content,
        status: 'completed',
        created_at: now,
        usage_estimated: false,
        context_truncated: false,
      },
      {
        id: localAssistantId,
        session_id: session.id,
        role: 'assistant',
        content: '',
        status: 'streaming',
        created_at: now,
        usage_estimated: false,
        context_truncated: false,
      },
    ]);
    setDraft('');
    const request = { session_id: session.id, content, client_request_id: crypto.randomUUID() };
    await executeRequest(request);
  };

  const selectSession = (sessionId: string) => {
    if (sessionId === activeId) return;
    abortRef.current?.abort();
    activeAssistantRef.current = null;
    retryRef.current = null;
    setSending(false);
    setSendError(null);
    setStatusText('');
    setMessages([]);
    setActiveId(sessionId);
  };

  if (configQuery.isLoading) {
    return <div className="py-16 text-center text-secondary">{t('common.loading')}</div>;
  }
  if (!configQuery.data?.enabled) {
    return (
      <section className="xb-surface flex min-h-96 flex-col items-center justify-center p-8 text-center">
        <Bot className="mb-4 h-10 w-10 text-muted" />
        <h1 className="text-xl font-semibold">{t('nav.ai')}</h1>
        <p className="mt-2 max-w-md text-sm text-secondary">{t('ai.disabled')}</p>
      </section>
    );
  }

  const activeSession = sessionsQuery.data?.find((session) => session.id === activeId);
  const quota = configQuery.data;
  return (
    <div className="grid min-h-[calc(100dvh-10rem)] gap-4 xl:grid-cols-[18rem_minmax(0,1fr)]">
      <aside className="xb-surface flex max-h-48 flex-col p-3 xl:max-h-none">
        <Button
          type="button"
          className="mb-3 w-full"
          disabled={createMutation.isPending || sending}
          onClick={() => void createMutation.mutateAsync()}
        >
          <Plus className="h-4 w-4" /> {t('ai.newSession')}
        </Button>
        <div className="flex gap-2 overflow-x-auto xl:flex-1 xl:flex-col xl:overflow-y-auto">
          {sessionsQuery.data?.map((session) => (
            <button
              type="button"
              key={session.id}
              onClick={() => selectSession(session.id)}
              className={cn(
                'min-w-48 rounded-xl border px-3 py-2.5 text-start transition-colors xl:min-w-0',
                session.id === activeId
                  ? 'border-brand/35 bg-brand-soft text-brand'
                  : 'border-transparent text-secondary hover:bg-subtle hover:text-foreground',
              )}
            >
              <span className="block truncate text-sm font-medium">{session.title}</span>
              <span className="mt-1 block truncate text-xs opacity-75">{session.model}</span>
            </button>
          ))}
        </div>
      </aside>

      <section className="xb-surface flex min-h-[36rem] flex-col overflow-hidden" aria-labelledby="ai-chat-title">
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-border px-4 py-3 sm:px-5">
          <div className="min-w-0">
            <h1 id="ai-chat-title" className="truncate text-sm font-semibold">
              {activeSession?.title ?? t('nav.ai')}
            </h1>
            <p className="mt-0.5 text-xs text-muted">
              {activeSession?.model ?? quota.model} · {t('ai.generalNotice')}
            </p>
          </div>
          <div className="flex items-center gap-2">
            <span className="text-xs text-secondary tabular-nums">
              {t('ai.quota', { used: quota.used_tokens.toLocaleString(), total: quota.daily_token_quota.toLocaleString() })}
            </span>
            {activeId && (
              <Button
                type="button"
                variant="ghost"
                size="icon"
                disabled={sending || deleteMutation.isPending}
                aria-label={t('ai.deleteSession')}
                onClick={() => {
                  if (window.confirm(t('ai.deleteConfirm'))) void deleteMutation.mutateAsync(activeId);
                }}
              >
                <Trash2 className="h-4 w-4" />
              </Button>
            )}
          </div>
        </header>

        <div className="flex-1 space-y-5 overflow-y-auto px-4 py-5 sm:px-6" aria-label={t('ai.messages')}>
          {messages.length === 0 && !messagesQuery.isLoading && (
            <div className="flex h-full min-h-64 flex-col items-center justify-center text-center">
              <div className="mb-4 rounded-2xl bg-brand-soft p-3 text-brand"><Bot className="h-7 w-7" /></div>
              <h2 className="text-lg font-semibold">{t('ai.emptyTitle')}</h2>
              <p className="mt-2 max-w-lg text-sm leading-6 text-secondary">{t('ai.emptyHint')}</p>
            </div>
          )}
          {messages.map((message) => (
            <article
              key={message.id}
              className={cn('flex gap-3', message.role === 'user' ? 'justify-end' : 'justify-start')}
            >
              {message.role === 'assistant' && (
                <div className="mt-1 shrink-0 rounded-lg bg-brand-soft p-2 text-brand"><Bot className="h-4 w-4" /></div>
              )}
              <div
                className={cn(
                  'max-w-[88%] rounded-2xl px-4 py-3 text-sm leading-6 sm:max-w-[80%]',
                  message.role === 'user' ? 'bg-brand text-brand-fg' : 'bg-subtle/70 text-foreground',
                )}
              >
                {message.role === 'assistant' ? (
                  <div className="xb-markdown"><ReactMarkdown remarkPlugins={[remarkGfm]}>{message.content}</ReactMarkdown></div>
                ) : (
                  <p className="whitespace-pre-wrap">{message.content}</p>
                )}
                {message.status === 'streaming' && <Loader2 className="mt-2 h-4 w-4 animate-spin text-brand" />}
                {message.context_truncated && <p className="mt-2 text-xs text-muted">{t('ai.truncated')}</p>}
                {message.error_code && <p className="mt-2 text-xs text-danger">{message.error_code}</p>}
              </div>
              {message.role === 'user' && <User className="mt-2 h-4 w-4 shrink-0 text-muted" />}
            </article>
          ))}
          <div ref={endRef} />
        </div>

        <div className="border-t border-border p-3 sm:p-4">
          {sendError && (
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-xl bg-danger/10 px-3 py-2 text-sm text-danger" role="alert">
              <span>{sendError}</span>
              {retryRef.current && (
                <Button type="button" variant="ghost" size="sm" onClick={() => {
                  const request = retryRef.current;
                  if (request) {
                    setMessages((current) => current.map((message) =>
                      message.id === activeAssistantRef.current && message.status === 'failed'
                        ? { ...message, status: 'streaming', content: '', error_code: null }
                        : message,
                    ));
                    void executeRequest(request);
                  }
                }}>{t('ai.retry')}</Button>
              )}
            </div>
          )}
          <form action="/api/v1/user/ai/message/send" method="post" onSubmit={(event) => void submitQuestion(event)} aria-labelledby="ai-input-label">
            <label id="ai-input-label" htmlFor="ai-question" className="mb-2 block text-xs font-medium text-secondary">
              {t('ai.inputLabel')}
            </label>
            <Textarea
              id="ai-question"
              name="content"
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey) {
                  event.preventDefault();
                  if (event.nativeEvent.isComposing || event.keyCode === 229 || sending) return;
                  event.currentTarget.form?.requestSubmit();
                }
              }}
              required
              maxLength={16_000}
              rows={3}
              placeholder={t('ai.inputPlaceholder')}
              className="max-h-64 resize-y text-base"
            />
            <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
              <p className="text-xs text-muted">{t('ai.keyboardHint')}</p>
              {sending ? (
                <Button type="button" variant="outline" onClick={() => abortRef.current?.abort()}>
                  <Square className="h-4 w-4" /> {t('ai.stop')}
                </Button>
              ) : (
                <Button type="submit" disabled={createMutation.isPending}>
                  <Send className="h-4 w-4" /> {t('ai.send')}
                </Button>
              )}
            </div>
          </form>
          <p className="sr-only" role="status" aria-live="polite">{statusText}</p>
        </div>
      </section>
    </div>
  );
}
