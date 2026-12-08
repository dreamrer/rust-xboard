use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::error::{AppError, AppResult};

use super::provider::normalize_provider_base_url;
use super::{AiPromptMessage, AiProvider, AiProviderTestResult, AiReasoningEffort, AiUsage};

pub const MAX_SSE_BUFFER_BYTES: usize = 1024 * 1024;
pub const MAX_TEST_RESPONSE_BYTES: usize = 256 * 1024;
pub const MAX_ASSISTANT_CONTENT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiUpstreamEvent {
    Thinking(String),
    Delta(String),
    Usage(AiUsage),
    Done,
}

#[derive(Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    done: bool,
}

impl SseDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<AppResult<AiUpstreamEvent>> {
        if self.done {
            return Vec::new();
        }
        if self.buffer.len().saturating_add(chunk.len()) > MAX_SSE_BUFFER_BYTES {
            self.done = true;
            self.buffer.clear();
            return vec![Err(upstream_protocol_error())];
        }
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some((position, delimiter_len)) = find_record_boundary(&self.buffer) {
            let record: Vec<u8> = self.buffer.drain(..position + delimiter_len).collect();
            let (mut decoded, failed) = self.decode_record(&record);
            events.append(&mut decoded);
            if failed || self.done {
                self.buffer.clear();
                break;
            }
        }
        events
    }

    pub fn finish(&mut self) -> Vec<AppResult<AiUpstreamEvent>> {
        if self.done {
            return Vec::new();
        }
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let record = std::mem::take(&mut self.buffer);
            let (mut decoded, failed) = self.decode_record(&record);
            events.append(&mut decoded);
            if failed {
                return events;
            }
        }
        self.done = true;
        events.push(Ok(AiUpstreamEvent::Done));
        events
    }

    fn decode_record(&mut self, record: &[u8]) -> (Vec<AppResult<AiUpstreamEvent>>, bool) {
        let text = match String::from_utf8(record.to_vec()) {
            Ok(text) => text,
            Err(_) => return (vec![Err(upstream_protocol_error())], true),
        };
        let data = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
        if data.trim().is_empty() {
            return (Vec::new(), false);
        }
        if data.trim() == "[DONE]" {
            self.done = true;
            return (vec![Ok(AiUpstreamEvent::Done)], false);
        }
        let value: Value = match serde_json::from_str(&data) {
            Ok(value) => value,
            Err(_) => return (vec![Err(upstream_protocol_error())], true),
        };
        if value.get("error").is_some() {
            return (vec![Err(upstream_protocol_error())], true);
        }

        let mut events = Vec::new();
        if let Some(thinking) = value
            .pointer("/choices/0/delta/reasoning_content")
            .or_else(|| value.pointer("/choices/0/delta/reasoning"))
            .and_then(Value::as_str)
            .filter(|content| !content.is_empty())
        {
            events.push(Ok(AiUpstreamEvent::Thinking(thinking.to_string())));
        }
        if let Some(content) = value
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
            .filter(|content| !content.is_empty())
        {
            events.push(Ok(AiUpstreamEvent::Delta(content.to_string())));
        }
        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
            let prompt_tokens = usage
                .get("prompt_tokens")
                .or_else(|| usage.get("input_tokens"))
                .and_then(Value::as_i64);
            let completion_tokens = usage
                .get("completion_tokens")
                .or_else(|| usage.get("output_tokens"))
                .and_then(Value::as_i64);
            if let (Some(prompt_tokens), Some(completion_tokens)) =
                (prompt_tokens, completion_tokens)
            {
                events.push(Ok(AiUpstreamEvent::Usage(AiUsage {
                    prompt_tokens: prompt_tokens.max(0),
                    completion_tokens: completion_tokens.max(0),
                })));
            }
        }
        (events, false)
    }
}

fn find_record_boundary(buffer: &[u8]) -> Option<(usize, usize)> {
    let lf = buffer
        .windows(2)
        .position(|window| window == b"\n\n")
        .map(|pos| (pos, 2));
    let crlf = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|pos| (pos, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn upstream_protocol_error() -> AppError {
    AppError::business(502, 50210, "AI 供应商返回了无法解析的流式数据")
}

fn upstream_http_error(status: reqwest::StatusCode) -> AppError {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        AppError::TooManyRequests("AI 供应商已限流，请稍后重试".into())
    } else if status.is_server_error() {
        AppError::business(502, 50211, "AI 供应商暂时不可用，请稍后重试")
    } else if status == reqwest::StatusCode::UNAUTHORIZED
        || status == reqwest::StatusCode::FORBIDDEN
    {
        AppError::business(502, 50212, "AI 供应商鉴权失败，请联系管理员")
    } else {
        AppError::business(502, 50213, "AI 供应商拒绝了请求，请检查模型和兼容参数")
    }
}

fn request_payload(
    provider: &AiProvider,
    messages: &[AiPromptMessage],
    stream: bool,
    max_output_tokens: i32,
    reasoning_effort: Option<AiReasoningEffort>,
) -> Value {
    let mut payload = json!({
        "model": provider.model,
        "messages": messages,
        "stream": stream,
    });
    payload[provider.max_tokens_field.as_str()] = json!(max_output_tokens);
    if let Some(effort) = reasoning_effort {
        payload["reasoning_effort"] = json!(effort.as_str());
    }
    if stream && provider.stream_usage {
        payload["stream_options"] = json!({ "include_usage": true });
    }
    payload
}

pub async fn test_connection(
    http: &reqwest::Client,
    provider: &AiProvider,
    api_key: &str,
) -> AppResult<AiProviderTestResult> {
    let safe_base_url =
        normalize_provider_base_url(&provider.base_url, provider.allow_private_base_url).await?;
    let started = Instant::now();
    let messages = vec![AiPromptMessage::new("user", "Reply with OK.")];
    // Reasoning models using `max_completion_tokens` consume reasoning tokens from the same budget;
    // keep the test budget small yet sufficient so valid models do not return empty content.
    let test_max_tokens = provider.max_output_tokens.min(
        if provider.max_tokens_field == "max_completion_tokens" {
            256
        } else {
            64
        },
    );
    let payload = request_payload(provider, &messages, false, test_max_tokens, None);
    let total_timeout = Duration::from_secs(provider.timeout_secs as u64);
    let mut response = tokio::time::timeout(
        total_timeout,
        http.post(format!("{safe_base_url}/chat/completions"))
            .bearer_auth(api_key)
            .json(&payload)
            .send(),
    )
    .await
    .map_err(|_| AppError::business(504, 50401, "AI 供应商测试连接超时"))?
    .map_err(|_| AppError::business(502, 50214, "无法连接 AI 供应商或请求超时"))?;
    if !response.status().is_success() {
        return Err(upstream_http_error(response.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = tokio::time::timeout(
        total_timeout.saturating_sub(started.elapsed()).max(Duration::from_secs(1)),
        response.chunk(),
    )
    .await
    .map_err(|_| AppError::business(504, 50401, "读取 AI 测试响应超时"))?
    .map_err(|_| AppError::business(502, 50215, "AI 供应商返回了无效的测试响应"))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_TEST_RESPONSE_BYTES {
            return Err(AppError::business(502, 50215, "AI 供应商测试响应体积过大"));
        }
        body.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&body)
        .map_err(|_| AppError::business(502, 50215, "AI 供应商返回了无效的测试响应"))?;
    if value.get("error").is_some() {
        return Err(AppError::business(502, 50215, "AI 供应商返回了错误响应"));
    }
    let has_text_content = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty());
    let has_reasoning_content = value
        .pointer("/choices/0/message/reasoning_content")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty());
    if !has_text_content && !has_reasoning_content {
        return Err(AppError::business(502, 50215, "AI 供应商响应缺少有效聊天内容"));
    }
    Ok(AiProviderTestResult {
        model: provider.model.clone(),
        latency_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
    })
}

pub async fn stream_chat(
    http: &reqwest::Client,
    provider: AiProvider,
    api_key: String,
    messages: Vec<AiPromptMessage>,
    reasoning_effort: Option<AiReasoningEffort>,
) -> AppResult<mpsc::Receiver<AppResult<AiUpstreamEvent>>> {
    // Re-validate outbound URL & DNS right before dialing to mitigate DNS rebinding after save.
    let safe_base_url =
        normalize_provider_base_url(&provider.base_url, provider.allow_private_base_url).await?;
    let endpoint = format!("{safe_base_url}/chat/completions");
    let idle_timeout = Duration::from_secs(provider.timeout_secs as u64);
    let payload = request_payload(
        &provider,
        &messages,
        true,
        provider.max_output_tokens,
        reasoning_effort,
    );
    let mut response = tokio::time::timeout(
        idle_timeout,
        http.post(&endpoint)
            .bearer_auth(&api_key)
            .json(&payload)
            .send(),
    )
    .await
    .map_err(|_| AppError::business(504, 50401, "AI 供应商响应超时"))?
    .map_err(|_| AppError::business(502, 50216, "无法连接 AI 供应商"))?;

    // Non-reasoning OpenAI-compatible models may reject `reasoning_effort` with 400/422;
    // gracefully fall back once without `reasoning_effort` so standard chat models keep working.
    if reasoning_effort.is_some()
        && matches!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY
        )
    {
        let fallback_payload =
            request_payload(&provider, &messages, true, provider.max_output_tokens, None);
        response = tokio::time::timeout(
            idle_timeout,
            http.post(&endpoint)
                .bearer_auth(&api_key)
                .json(&fallback_payload)
                .send(),
        )
        .await
        .map_err(|_| AppError::business(504, 50401, "AI 供应商响应超时"))?
        .map_err(|_| AppError::business(502, 50216, "无法连接 AI 供应商"))?;
    }

    if !response.status().is_success() {
        return Err(upstream_http_error(response.status()));
    }

    let (tx, rx) = mpsc::channel(32);
    tokio::spawn(async move {
        let mut response = response;
        let mut decoder = SseDecoder::default();
        loop {
            let chunk = match tokio::time::timeout(idle_timeout, response.chunk()).await {
                Ok(Ok(Some(chunk))) => chunk,
                Ok(Ok(None)) => break,
                Ok(Err(_)) => {
                    let _ = tx
                        .send(Err(AppError::business(502, 50217, "读取 AI 流式响应失败")))
                        .await;
                    return;
                }
                Err(_) => {
                    let _ = tx
                        .send(Err(AppError::business(504, 50402, "AI 流式响应空闲超时")))
                        .await;
                    return;
                }
            };
            let mut terminal = false;
            for event in decoder.push(&chunk) {
                if event.is_err() {
                    terminal = true;
                }
                if matches!(event, Ok(AiUpstreamEvent::Done)) {
                    terminal = true;
                }
                if tx.send(event).await.is_err() {
                    return;
                }
            }
            if terminal {
                return;
            }
        }
        for event in decoder.finish() {
            if tx.send(event).await.is_err() {
                return;
            }
        }
    });
    Ok(rx)
}
