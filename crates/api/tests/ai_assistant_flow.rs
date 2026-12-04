use serde_json::Value;

#[test]
fn ai_routes_and_write_only_provider_schema_are_in_openapi() {
    let spec = xboard_api::build_openapi_3_0_json();
    for path in [
        "/api/v1/user/ai/config",
        "/api/v1/user/ai/session/create",
        "/api/v1/user/ai/session/fetch",
        "/api/v1/user/ai/session/delete",
        "/api/v1/user/ai/message/fetch",
        "/api/v1/user/ai/message/send",
        "/api/v2/{secure_path}/ai/provider/fetch",
        "/api/v2/{secure_path}/ai/provider/save",
        "/api/v2/{secure_path}/ai/provider/test",
        "/api/v2/{secure_path}/ai/provider/delete",
        "/api/v2/{secure_path}/ai/provider/clearKey",
        "/api/v2/{secure_path}/ai/settings/fetch",
        "/api/v2/{secure_path}/ai/settings/save",
    ] {
        let pointer = format!("/paths/{}", path.replace('/', "~1"));
        assert!(spec.pointer(&pointer).is_some(), "missing {path}");
    }

    let provider = spec
        .pointer("/components/schemas/AiProviderDto")
        .and_then(Value::as_object)
        .unwrap();
    let properties = provider
        .get("properties")
        .and_then(Value::as_object)
        .unwrap();
    assert!(properties.contains_key("has_key"));
    assert!(!properties.contains_key("api_key_ciphertext"));
    assert!(!properties.contains_key("api_key_nonce"));

    let send = spec
        .pointer("/paths/~1api~1v1~1user~1ai~1message~1send/post/responses/200/content")
        .and_then(Value::as_object)
        .unwrap();
    assert!(send.contains_key("text/event-stream"));
}
