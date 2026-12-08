import {
  ApiRequestError,
  readStoredAuth,
  UNAUTHORIZED_EVENT,
  writeStoredAuth,
  type Schemas,
} from '@/api/client';
import {
  isRetryableHttpStatus,
  type AiStreamEvent,
} from './ai-stream-state';

export {
  applyStreamDelta,
  applyStreamDone,
  applyStreamError,
  applyStreamInterrupted,
  applyStreamNetworkFailure,
  applyStreamThinking,
  isRetryableHttpStatus,
  prepareRetryMessages,
  type AiMessageItem,
  type AiStreamEvent,
} from './ai-stream-state';

export function isRetryableAiError(error: unknown): boolean {
  if (error instanceof ApiRequestError) {
    return isRetryableHttpStatus(error.status);
  }
  return isRetryableHttpStatus(null);
}

interface StreamCallbacks {
  onThinking?: (messageId: number, content: string) => void;
  onDelta: (messageId: number, content: string) => void;
  onDone: (event: Extract<AiStreamEvent, { type: 'done' }>) => void;
  onError: (event: Extract<AiStreamEvent, { type: 'error' }>) => void;
}

function parseEvent(value: unknown): AiStreamEvent | null {
  if (typeof value !== 'object' || value === null || !('type' in value)) return null;
  const type = value.type;
  if (type === 'thinking') {
    return 'message_id' in value && typeof value.message_id === 'number' &&
      'content' in value && typeof value.content === 'string'
      ? (value as AiStreamEvent)
      : null;
  }
  if (type === 'delta') {
    return 'message_id' in value && typeof value.message_id === 'number' &&
      'content' in value && typeof value.content === 'string'
      ? (value as AiStreamEvent)
      : null;
  }
  if (type === 'done') {
    return 'message_id' in value && typeof value.message_id === 'number' &&
      'usage' in value && typeof value.usage === 'object' && value.usage !== null &&
      'context_truncated' in value && typeof value.context_truncated === 'boolean'
      ? (value as AiStreamEvent)
      : null;
  }
  if (type === 'error') {
    return 'code' in value && typeof value.code === 'string' &&
      'message' in value && typeof value.message === 'string'
      ? (value as AiStreamEvent)
      : null;
  }
  return null;
}

function dispatchBlock(block: string, callbacks: StreamCallbacks): boolean {
  const data = block
    .split(/\r?\n/)
    .filter((line) => line.startsWith('data:'))
    .map((line) => line.slice(5).replace(/^ /, ''))
    .join('\n');
  if (!data.trim()) return false;
  let parsed: unknown;
  try {
    parsed = JSON.parse(data);
  } catch {
    throw new ApiRequestError('AI 返回了无法解析的流式数据', 502);
  }
  const event = parseEvent(parsed);
  if (!event) throw new ApiRequestError('AI 返回了无法识别的流式事件', 502);
  switch (event.type) {
    case 'thinking':
      callbacks.onThinking?.(event.message_id, event.content);
      return false;
    case 'delta':
      callbacks.onDelta(event.message_id, event.content);
      return false;
    case 'done':
      callbacks.onDone(event);
      return true;
    case 'error':
      callbacks.onError(event);
      return true;
  }
}

export async function streamAiMessage(
  request: Schemas['AiSendRequest'],
  callbacks: StreamCallbacks,
  signal: AbortSignal,
): Promise<void> {
  const baseUrl = import.meta.env.VITE_API_BASE_URL ?? '';
  const headers = new Headers({
    Accept: 'text/event-stream',
    'Content-Type': 'application/json',
  });
  const session = readStoredAuth();
  if (session?.authData) headers.set('Authorization', session.authData);

  const response = await fetch(`${baseUrl}/api/v1/user/ai/message/send`, {
    method: 'POST',
    headers,
    body: JSON.stringify(request),
    signal,
    cache: 'no-store',
  });
  if (response.status === 401 || response.status === 403) {
    writeStoredAuth(null);
    window.dispatchEvent(new CustomEvent(UNAUTHORIZED_EVENT));
  }
  if (!response.ok) {
    const text = await response.text();
    let message = 'AI 请求失败，请稍后重试';
    try {
      const body: unknown = JSON.parse(text);
      if (typeof body === 'object' && body !== null && 'message' in body && typeof body.message === 'string') {
        message = body.message;
      }
    } catch {
      // Non-JSON proxy errors use the safe generic message.
    }
    throw new ApiRequestError(message, response.status);
  }
  if (!response.headers.get('content-type')?.includes('text/event-stream') || !response.body) {
    throw new ApiRequestError('服务端未返回有效的 AI 流式响应', 502);
  }

  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let finished = false;
  while (!finished) {
    const { done, value } = await reader.read();
    buffer += done ? decoder.decode() : decoder.decode(value, { stream: true });
    while (true) {
      const match = buffer.match(/\r\n\r\n|\n\n/);
      if (!match || match.index === undefined) break;
      const block = buffer.slice(0, match.index);
      buffer = buffer.slice(match.index + match[0].length);
      if (dispatchBlock(block, callbacks)) {
        finished = true;
        await reader.cancel().catch(() => undefined);
        break;
      }
    }
    if (done) break;
  }
  if (!finished && buffer.trim()) {
    finished = dispatchBlock(buffer, callbacks);
  }
  if (!finished) {
    throw new ApiRequestError('AI 流式响应意外结束', 502);
  }
}
