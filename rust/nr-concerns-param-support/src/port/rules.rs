use serde_json::{Value, json};

pub fn all() -> Vec<Value> {
    vec![
        json!({"match":"claude"}),
        json!({"provider":"github","match":"gpt-5.4"}),
        json!({"provider":"github","match":"github-claude"}),
        json!({"provider":"cloudflare-ai","flattenContent":true}),
        json!({"provider":"volcengine-ark","match":"glm-5","clampToModelMaxOutput":true}),
        json!({"provider":"volcengine-ark","match":"kimi","maxOutputCap":32768,"clampToModelMaxOutput":true}),
        json!({"provider":"groq","dropMessageFields":["reasoning_content","reasoning","reasoning_details"]}),
        json!({"provider":"mistral","dropMessageFields":["reasoning_content","reasoning","reasoning_details"]}),
        json!({"provider":"cerebras","dropMessageFields":["reasoning_content","reasoning","reasoning_details"]}),
        json!({
            "provider":"nvidia","drop":["client_metadata","prompt_cache_key","service_tier","anthropic_beta","thinking_budget","user_id","custom_field"],"renameMessageFields":{"reasoning":"reasoning_content"},"coerceToolSchemaNumbers":true
        }),
        json!({"provider":"nvidia","match":"minimax","drop":["thinking"]}),
        json!({"provider":"opencode-go","match":"^deepseek","drop":["response_format"]}),
        json!({"provider":"openai","renameParams":{"max_tokens":"max_completion_tokens"}}),
    ]
}
