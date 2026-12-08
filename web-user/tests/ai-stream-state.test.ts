import assert from 'node:assert/strict';
import test from 'node:test';

import {
  applyStreamDelta,
  applyStreamDone,
  applyStreamError,
  applyStreamInterrupted,
  applyStreamNetworkFailure,
  applyStreamThinking,
  isRetryableHttpStatus,
  prepareRetryMessages,
  type AiMessageItem,
} from '../src/lib/ai-stream-state.ts';

const TEST_SESSION_ID = '00000000-0000-4000-8000-000000000007';

function makeOptimisticTurn(localUserId = -100, localAssistantId = -101): AiMessageItem[] {
  return [
    {
      id: localUserId,
      session_id: TEST_SESSION_ID,
      role: 'user',
      content: '你好',
      status: 'completed',
      created_at: 1_700_000_000,
      usage_estimated: false,
      context_truncated: false,
    },
    {
      id: localAssistantId,
      session_id: TEST_SESSION_ID,
      role: 'assistant',
      content: '',
      status: 'streaming',
      created_at: 1_700_000_000,
      usage_estimated: false,
      context_truncated: false,
    },
  ];
}

test('streaming delta transitions negative placeholder id to DB message_id and accumulates chunks', () => {
  let messages = makeOptimisticTurn(-100, -101);
  let activeAssistantId: number | null = -101;

  // First delta arrives with positive DB message_id = 42; caller captures prevId before mutating ref.
  const prev1 = activeAssistantId;
  activeAssistantId = 42;
  messages = applyStreamDelta(messages, prev1, 42, '你好');
  assert.equal(messages[1].id, 42);
  assert.equal(messages[1].content, '你好');
  assert.equal(messages[1].status, 'streaming');

  // Second delta matches DB id = 42 and appends cleanly.
  const prev2 = activeAssistantId;
  activeAssistantId = 42;
  messages = applyStreamDelta(messages, prev2, 42, '，世界');
  assert.equal(messages[1].id, 42);
  assert.equal(messages[1].content, '你好，世界');

  // Done event finalizes bubble with usage metadata.
  const prev3 = activeAssistantId;
  activeAssistantId = 42;
  messages = applyStreamDone(messages, prev3, {
    type: 'done',
    message_id: 42,
    usage: { prompt_tokens: 12, completion_tokens: 5 },
    usage_estimated: false,
    context_truncated: true,
  });
  assert.equal(messages[1].status, 'completed');
  assert.equal(messages[1].prompt_tokens, 12);
  assert.equal(messages[1].completion_tokens, 5);
  assert.equal(messages[1].context_truncated, true);
});

test('thinking deltas transition placeholder id to DB id and preserve reasoning across answer deltas', () => {
  let messages = makeOptimisticTurn(-500, -501);
  let activeAssistantId: number | null = -501;

  const prev1 = activeAssistantId;
  activeAssistantId = 77;
  messages = applyStreamThinking(messages, prev1, 77, '先分析问题，');
  assert.equal(messages[1].id, 77);
  assert.equal(messages[1].reasoning_content, '先分析问题，');
  assert.equal(messages[1].content, '');

  const prev2 = activeAssistantId;
  activeAssistantId = 77;
  messages = applyStreamThinking(messages, prev2, 77, '再给出结论。');
  assert.equal(messages[1].reasoning_content, '先分析问题，再给出结论。');

  const prev3 = activeAssistantId;
  activeAssistantId = 77;
  messages = applyStreamDelta(messages, prev3, 77, '最终回答');
  assert.equal(messages[1].reasoning_content, '先分析问题，再给出结论。');
  assert.equal(messages[1].content, '最终回答');
});

test('done or error arriving before any delta still transitions placeholder id to DB id', () => {
  const doneMessages = applyStreamDone(makeOptimisticTurn(-200, -201), -201, {
    type: 'done',
    message_id: 99,
    usage: { prompt_tokens: 10, completion_tokens: 1 },
    usage_estimated: true,
    context_truncated: false,
  });
  assert.equal(doneMessages[1].id, 99);
  assert.equal(doneMessages[1].status, 'completed');

  const errorMessages = applyStreamError(makeOptimisticTurn(-300, -301), -301, {
    type: 'error',
    message_id: 105,
    code: 'upstream_timeout',
    message: 'timeout',
  });
  assert.equal(errorMessages[1].id, 105);
  assert.equal(errorMessages[1].status, 'failed');
  assert.equal(errorMessages[1].error_code, 'upstream_timeout');
});

test('interrupt and network failure update only active streaming bubble', () => {
  const interrupted = applyStreamInterrupted(makeOptimisticTurn(-10, -11), -11);
  assert.equal(interrupted[1].status, 'interrupted');

  const failed = applyStreamNetworkFailure(makeOptimisticTurn(-10, -11), -11);
  assert.equal(failed[1].status, 'failed');
  assert.equal(failed[1].error_code, 'network_error');
});

test('prepareRetryMessages reuses failed bubble or recreates turn if history cleared it', () => {
  const request = {
    session_id: TEST_SESSION_ID,
    content: '重试测试',
    client_request_id: '11111111-1111-4111-8111-111111111111',
    reasoning_effort: 'high' as const,
  };

  // Case 1: failed placeholder still present -> flip back to streaming in place and clear stale reasoning.
  let failed = applyStreamThinking(makeOptimisticTurn(-10, -11), -11, -11, '旧推理');
  failed = applyStreamNetworkFailure(failed, -11);
  const reused = prepareRetryMessages(failed, request, -11, 1_700_000_010);
  assert.equal(reused.assistantId, -11);
  assert.equal(reused.messages.length, 2);
  assert.equal(reused.messages[1].status, 'streaming');
  assert.equal(reused.messages[1].error_code, null);
  assert.equal(reused.messages[1].reasoning_content, null);

  // Case 2: failed placeholder missing -> append fresh optimistic user + streaming assistant pair.
  const recreated = prepareRetryMessages([], request, -11, 1_700_000_020);
  assert.equal(recreated.messages.length, 2);
  assert.equal(recreated.messages[0].role, 'user');
  assert.equal(recreated.messages[0].content, '重试测试');
  assert.equal(recreated.messages[1].id, recreated.assistantId);
  assert.equal(recreated.messages[1].status, 'streaming');
});

test('isRetryableHttpStatus rejects 4xx client errors except 429 and accepts 5xx/network', () => {
  assert.equal(isRetryableHttpStatus(400), false);
  assert.equal(isRetryableHttpStatus(401), false);
  assert.equal(isRetryableHttpStatus(403), false);
  assert.equal(isRetryableHttpStatus(422), false);
  assert.equal(isRetryableHttpStatus(429), true);
  assert.equal(isRetryableHttpStatus(500), true);
  assert.equal(isRetryableHttpStatus(502), true);
  assert.equal(isRetryableHttpStatus(504), true);
  assert.equal(isRetryableHttpStatus(null), true);
});
