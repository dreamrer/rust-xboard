import type { Schemas } from '@/api/client';

export type AiStreamEvent = Schemas['AiStreamEvent'];
export type AiMessageItem = Schemas['AiMessageDto'];

export function applyStreamThinking(
  messages: AiMessageItem[],
  targetId: number | null,
  messageId: number,
  content: string,
): AiMessageItem[] {
  return messages.map((message) =>
    (message.id === targetId || message.id === messageId) && message.status === 'streaming'
      ? {
          ...message,
          id: messageId,
          reasoning_content: `${message.reasoning_content ?? ''}${content}`,
        }
      : message,
  );
}

export function applyStreamDelta(
  messages: AiMessageItem[],
  targetId: number | null,
  messageId: number,
  content: string,
): AiMessageItem[] {
  return messages.map((message) =>
    (message.id === targetId || message.id === messageId) && message.status === 'streaming'
      ? { ...message, id: messageId, content: `${message.content}${content}` }
      : message,
  );
}

export function applyStreamDone(
  messages: AiMessageItem[],
  targetId: number | null,
  event: Extract<AiStreamEvent, { type: 'done' }>,
): AiMessageItem[] {
  return messages.map((message) =>
    message.id === targetId || message.id === event.message_id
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
  );
}

export function applyStreamError(
  messages: AiMessageItem[],
  targetId: number | null,
  event: Extract<AiStreamEvent, { type: 'error' }>,
): AiMessageItem[] {
  return messages.map((message) =>
    (message.id === targetId || (event.message_id != null && message.id === event.message_id)) &&
    message.status === 'streaming'
      ? {
          ...message,
          id: event.message_id ?? message.id,
          status: 'failed',
          error_code: event.code,
        }
      : message,
  );
}

export function applyStreamInterrupted(
  messages: AiMessageItem[],
  targetId: number | null,
): AiMessageItem[] {
  return messages.map((message) =>
    message.id === targetId && message.status === 'streaming'
      ? { ...message, status: 'interrupted' }
      : message,
  );
}

export function applyStreamNetworkFailure(
  messages: AiMessageItem[],
  targetId: number | null,
): AiMessageItem[] {
  return messages.map((message) =>
    message.id === targetId && message.status === 'streaming'
      ? { ...message, status: 'failed', error_code: 'network_error' }
      : message,
  );
}

export function prepareRetryMessages(
  messages: AiMessageItem[],
  request: Schemas['AiSendRequest'],
  targetAssistantId: number | null,
  nowSecs: number,
): { messages: AiMessageItem[]; assistantId: number } {
  const existing = messages.find(
    (message) => message.id === targetAssistantId && message.status === 'failed',
  );
  if (existing) {
    return {
      assistantId: existing.id,
      messages: messages.map((message) =>
        message.id === existing.id
          ? {
              ...message,
              status: 'streaming',
              content: '',
              reasoning_content: null,
              error_code: null,
            }
          : message,
      ),
    };
  }
  const localUserId = -Date.now();
  const localAssistantId = localUserId - 1;
  return {
    assistantId: localAssistantId,
    messages: [
      ...messages,
      {
        id: localUserId,
        session_id: request.session_id,
        role: 'user',
        content: request.content,
        status: 'completed',
        created_at: nowSecs,
        usage_estimated: false,
        context_truncated: false,
      },
      {
        id: localAssistantId,
        session_id: request.session_id,
        role: 'assistant',
        content: '',
        status: 'streaming',
        created_at: nowSecs,
        usage_estimated: false,
        context_truncated: false,
      },
    ],
  };
}

export function isRetryableHttpStatus(status: number | null): boolean {
  return status === null || status === 429 || status >= 500;
}
