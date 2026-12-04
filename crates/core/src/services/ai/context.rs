use crate::error::{AppError, AppResult};

use super::{AiPromptMessage, AiProvider};

pub const AI_SYSTEM_PROMPT: &str = "You are Xboard's general-purpose AI assistant. You do not have access to the user's account, orders, subscription credentials, plans, nodes, or tickets unless the user explicitly pastes the relevant text. Never claim that you queried or changed account state. Answer in the user's language, be honest about uncertainty, and direct account-specific requests to the panel's existing pages or human support.";

pub fn estimate_tokens(content: &str) -> i64 {
    let bytes = content.len() as i64;
    bytes.saturating_add(1).saturating_div(2).max(1)
}

fn message_tokens(message: &AiPromptMessage) -> i64 {
    estimate_tokens(&message.content).saturating_add(4)
}

pub fn build_prompt(
    provider: &AiProvider,
    history: &[AiPromptMessage],
    question: &str,
) -> AppResult<(Vec<AiPromptMessage>, bool, i64)> {
    let budget = i64::from(provider.context_window)
        .saturating_sub(i64::from(provider.max_output_tokens))
        .saturating_sub(512);
    if budget <= 0 {
        return Err(AppError::validation(
            "模型上下文不足以容纳系统提示和输出预算",
        ));
    }

    let system = AiPromptMessage::new("system", AI_SYSTEM_PROMPT);
    let current = AiPromptMessage::new("user", question.trim());
    let mut used = message_tokens(&system).saturating_add(message_tokens(&current));
    if used > budget {
        return Err(AppError::validation(
            "当前问题超出所选模型的上下文预算，请缩短问题或新建会话",
        ));
    }

    let eligible: Vec<&AiPromptMessage> = history
        .iter()
        .filter(|message| {
            matches!(message.role.as_str(), "user" | "assistant") && !message.content.is_empty()
        })
        .collect();
    let mut selected = vec![current];
    let mut included = 0_usize;
    for message in eligible.iter().rev() {
        let cost = message_tokens(message);
        if used.saturating_add(cost) > budget {
            break;
        }
        selected.insert(0, (*message).clone());
        used = used.saturating_add(cost);
        included += 1;
    }

    let mut prompt = Vec::with_capacity(selected.len() + 1);
    prompt.push(system);
    prompt.extend(selected);
    let truncated = included < eligible.len();
    let reserved = used.saturating_add(i64::from(provider.max_output_tokens));
    Ok((prompt, truncated, reserved))
}
