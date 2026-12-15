use std::io::{BufRead, BufReader, Read};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use serde_json::{Value, json};

use super::{RESPONSES_URL, Selection, access, bearer, bounded_json, http_agent, transport_error};
use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::summaries::SummaryModel;

pub(crate) struct Session(pub Arc<Db>, pub Selection);

fn payload(model: &str, instructions: &str, input: &str, schema: &Value, output: usize) -> Value {
    json!({
        "model": model, "store": false, "stream": true,
        "instructions": format!("{instructions}\n請把回答控制在約 {output} tokens 內。只輸出符合這個 schema 的 JSON，省略 Markdown。\n{schema}"),
        "input": [{"role": "user", "content": input}]
    })
}

impl SummaryModel for Session {
    fn generate(
        &self,
        system: &str,
        input: &str,
        schema: Value,
        _context: usize,
        output: usize,
        cancel: &AtomicBool,
    ) -> AppResult<String> {
        let body = payload(&self.1.slug, system, input, &schema, output);
        let agent = http_agent(Duration::from_secs(180));
        for attempt in 0..2 {
            cancelled(cancel)?;
            let token = access(&self.0, &self.1.account, &self.1.revision, true)?;
            cancelled(cancel)?;
            let response = agent
                .post(RESPONSES_URL)
                .header("authorization", bearer(&token)?)
                .header("accept", "text/event-stream")
                .send_json(&body)
                .map_err(transport_error)?;
            let result = if response.status().is_success() {
                stream(response.into_body().into_reader(), cancel)
            } else {
                Err(http_error(response))
            };
            if result
                .as_ref()
                .is_err_and(|error| error.code() == "CHATGPT_USAGE_LIMIT")
            {
                super::mark_usage_limit(&self.0, &self.1)?;
            }
            match result {
                Err(error) if error.code() == "CHATGPT_TEMPORARY" && attempt == 0 => {
                    for _ in 0..5 {
                        cancelled(cancel)?;
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                result => return result,
            }
        }
        unreachable!()
    }
}

fn cancelled(cancel: &AtomicBool) -> AppResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(crate::jobs::cancelled())
    } else {
        Ok(())
    }
}

fn problem(code: Option<&str>, status: u16) -> AppError {
    match (code, status) {
        (Some("subscription_sharing_usage_limit_exceeded"), _) => super::usage_limit(),
        (_, 429) => AppError::coded("CHATGPT_RATE_LIMIT", "OpenAI 請求過多，請稍後再試"),
        (Some("subscription_sharing_user_not_eligible"), _) => AppError::coded(
            "CHATGPT_NOT_ELIGIBLE",
            "這個 ChatGPT 帳號或工作區目前無法使用方案額度",
        ),
        (
            Some(
                "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable",
            ),
            _,
        )
        | (_, 503) => AppError::coded(
            "CHATGPT_TEMPORARY",
            "ChatGPT 暫時無法確認方案用量，請稍後重試",
        ),
        (
            Some(
                "subscription_sharing_route_not_supported"
                | "subscription_sharing_unsupported_capability",
            ),
            _,
        ) => AppError::coded(
            "CHATGPT_UNSUPPORTED",
            "目前的 ChatGPT 預覽不支援這個模型或請求",
        ),
        (Some("content_filter" | "content_policy_violation"), _) => AppError::coded(
            "CHATGPT_CONTENT_FILTER",
            "ChatGPT 的安全篩選拒絕了內容，可改用本機模型",
        ),
        (
            Some("chatpass_v2_scope_not_authorized" | "chatpass_v2_invalid_authorization_context"),
            _,
        )
        | (_, 403) => AppError::coded(
            "CHATGPT_PERMISSION",
            "OpenAI 拒絕了這項方案請求。請檢查帳號、工作區及方案權限",
        ),
        (_, 401) => super::auth_error(),
        (_, 0) => invalid(),
        (_, status) => AppError::coded("CHATGPT_HTTP", format!("OpenAI 回應錯誤（HTTP {status}）")),
    }
}

pub(super) fn http_error(response: ureq::http::Response<ureq::Body>) -> AppError {
    let status = response.status().as_u16();
    let request_id = response
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|id| {
            id.len() <= 100
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        })
        .map(str::to_owned);
    let body = bounded_json::<Value>(response).ok();
    let code = body
        .as_ref()
        .and_then(|v| v.pointer("/error/code"))
        .and_then(Value::as_str);
    let error = problem(code, status);
    tracing::info!(
        status,
        code = error.code(),
        ?request_id,
        "ChatGPT request failed"
    );
    error
}

fn invalid() -> AppError {
    AppError::coded("CHATGPT_RESPONSE", "ChatGPT 未傳回完整的摘要結果")
}

fn stream(reader: impl Read, cancel: &AtomicBool) -> AppResult<String> {
    let mut reader = BufReader::new(reader.take(8 * 1024 * 1024));
    let mut text = String::new();
    let mut frame = String::new();
    let mut line = String::new();
    loop {
        cancelled(cancel)?;
        line.clear();
        if reader.read_line(&mut line).map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut
                || matches!(
                    error
                        .get_ref()
                        .and_then(|e| e.downcast_ref::<ureq::Error>()),
                    Some(ureq::Error::Timeout(_))
                )
            {
                AppError::coded("CHATGPT_TIMEOUT", "ChatGPT 服務逾時，請稍後重試")
            } else {
                super::network_error()
            }
        })? == 0
        {
            return Err(invalid());
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some(data) = line.strip_prefix("data:") {
            if !frame.is_empty() {
                frame.push('\n');
            }
            frame.push_str(data.strip_prefix(' ').unwrap_or(data));
        } else if line.is_empty() && !frame.is_empty() {
            let event: Value = serde_json::from_str(&frame).map_err(|_| invalid())?;
            frame.clear();
            match event["type"].as_str() {
                Some("response.output_text.delta") => {
                    text.push_str(event["delta"].as_str().ok_or_else(invalid)?);
                    if text.len() > 1024 * 1024 {
                        return Err(invalid());
                    }
                }
                Some("response.completed") if !text.trim().is_empty() => {
                    let text = text.trim();
                    let clean = text
                        .strip_prefix("```json")
                        .or_else(|| text.strip_prefix("```"))
                        .and_then(|part| part.strip_suffix("```"))
                        .map_or(text, str::trim);
                    return Ok(clean.to_owned());
                }
                Some("response.completed") => return Err(invalid()),
                Some("response.failed" | "error") => {
                    let code = event
                        .pointer("/response/error/code")
                        .or_else(|| event.get("code"))
                        .and_then(Value::as_str);
                    return Err(problem(code, 0));
                }
                Some("response.incomplete")
                    if event
                        .pointer("/response/incomplete_details/reason")
                        .and_then(Value::as_str)
                        == Some("content_filter") =>
                {
                    return Err(problem(Some("content_filter"), 0));
                }
                Some("response.incomplete") => return Err(invalid()),
                Some("response.refusal.delta" | "response.refusal.done") => {
                    return Err(problem(Some("content_filter"), 0));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_body_uses_only_documented_http_fields() {
        let body = payload(
            "test-model",
            "system instructions",
            "transcript",
            &json!({"type":"object"}),
            800,
        );
        assert!(body["instructions"].as_str().unwrap().contains("800"));
        assert_eq!(
            body["input"],
            json!([{"role":"user","content":"transcript"}])
        );
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body.as_object().unwrap().len(), 5);
    }

    #[test]
    fn streams_need_completion_and_surface_limits_after_partial_text() {
        let part = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"{}\"}\r\n\r\n";
        let cancel = AtomicBool::new(false);
        assert_eq!(
            stream(part.as_bytes(), &cancel).unwrap_err().code(),
            "CHATGPT_RESPONSE"
        );
        let full = format!("{part}data: {{\"type\":\"response.completed\"}}\n\n");
        assert_eq!(stream(full.as_bytes(), &cancel).unwrap(), "{}");
        let limit = format!(
            "{part}data: {{\"type\":\"response.failed\",\"response\":{{\"error\":{{\"code\":\"subscription_sharing_usage_limit_exceeded\"}}}}}}\n\n"
        );
        assert_eq!(
            stream(limit.as_bytes(), &cancel).unwrap_err().code(),
            "CHATGPT_USAGE_LIMIT"
        );
    }
}
