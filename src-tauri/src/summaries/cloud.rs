use sha2::{Digest, Sha256};

use super::*;
use crate::chatgpt;
use crate::cloud_summary::{self, Model, Session};
use crate::jobs::{JobKind, JobQueue};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirmation {
    fingerprint: String,
    anonymize_speakers: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    service: String,
    endpoint: String,
    estimated_chars: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_label: Option<String>,
    confirmation: Confirmation,
}

enum Target {
    Cloud(Model),
    ChatGpt(chatgpt::Selection),
}

struct ModelInfo<'a> {
    name: &'a str,
    endpoint: &'a str,
    model: &'a str,
    revision: &'a str,
    context: usize,
    output: usize,
    account_label: Option<&'a str>,
}

impl Target {
    fn info(&self, detail: DetailLevel) -> ModelInfo<'_> {
        match self {
            Self::Cloud(model) => ModelInfo {
                name: &model.input.name,
                endpoint: &model.input.endpoint,
                model: &model.input.model,
                revision: &model.revision,
                context: model.input.context,
                output: model.input.output,
                account_label: None,
            },
            Self::ChatGpt(selected) => ModelInfo {
                name: "ChatGPT",
                endpoint: chatgpt::RESPONSES_URL,
                model: &selected.slug,
                revision: &selected.revision,
                context: 64_000,
                output: detail.output_tokens(),
                account_label: Some(&selected.label),
            },
        }
    }

    fn session(&self, db: &Arc<Db>) -> AppResult<Box<dyn SummaryModel>> {
        match self {
            Self::Cloud(model) => Ok(Box::new(Session::open(model)?)),
            Self::ChatGpt(selected) => Ok(Box::new(chatgpt::Session(db.clone(), selected.clone()))),
        }
    }
}

struct Prepared {
    target: Target,
    template: Template,
    rows: Vec<SourceRow>,
    prompt: String,
    chunks: Vec<Chunk>,
    schema: Value,
    aliases: Vec<(String, String)>,
    fingerprint: String,
}

pub fn consent_required() -> AppError {
    AppError::coded(
        "CLOUD_CONSENT_REQUIRED",
        "請確認要送出的逐字稿與雲端服務後，再開始產生摘要",
    )
}

/// The user agreed that automatic summaries send transcripts to the chosen cloud model
/// without the per-summary confirmation (docs/CLOUD_DEFAULT_PLAN.md 4.4).
pub const AUTO_CONSENT_KEY: &str = "cloud_summary.auto_consent";

pub fn auto_consent(c: &Connection) -> AppResult<bool> {
    Ok(crate::db::settings::get(c, AUTO_CONSENT_KEY)?.and_then(|v| v.as_bool()).unwrap_or(false))
}

fn auto_consent_required() -> AppError {
    AppError::coded("CLOUD_CONSENT_REQUIRED", "自動摘要使用雲端模型前，需要先同意把逐字稿送到摘要服務")
}

/// A cloud model or ChatGPT plan can take automatic summaries.
pub fn check_auto(c: &Connection, model_id: &str) -> AppResult<()> {
    if !auto_consent(c)? {
        return Err(auto_consent_required());
    }
    if model_id.starts_with("chatgpt:") {
        chatgpt::resolve(c, model_id).map(drop)
    } else {
        cloud_summary::find(c, model_id).map(drop)
    }
}

/// The approval an automatic summary runs with: made when the job runs, from the
/// transcript as it is then, because the consent covers whatever was transcribed.
pub(super) fn auto_approval(c: &Connection, request: &SummaryRequest) -> AppResult<Confirmation> {
    if !auto_consent(c)? {
        return Err(auto_consent_required());
    }
    let prepared = prepare(c, request, false)?;
    Ok(Confirmation { fingerprint: prepared.fingerprint, anonymize_speakers: false })
}

fn alias(index: usize) -> String {
    let mut index = index + 1;
    let mut letters = Vec::new();
    while index != 0 {
        index -= 1;
        letters.push((b'A' + (index % 26) as u8) as char);
        index /= 26;
    }
    let label: String = letters.into_iter().rev().collect();
    // Brackets make replacements of A and AA unambiguous.
    format!("【講者 {label}】")
}

fn swap_names(text: &str, replacements: &[(String, String)]) -> String {
    let mut output = String::new();
    let mut remaining = text;
    while !remaining.is_empty() {
        let next = replacements
            .iter()
            .filter_map(|(from, to)| {
                remaining
                    .find(from)
                    .map(|start| (start, std::cmp::Reverse(from.len()), to))
            })
            .min();
        let Some((start, std::cmp::Reverse(length), to)) = next else {
            output.push_str(remaining);
            break;
        };
        output.push_str(&remaining[..start]);
        output.push_str(to);
        remaining = &remaining[start + length..];
    }
    output
}

fn prepare(c: &Connection, request: &SummaryRequest, anonymize: bool) -> AppResult<Prepared> {
    let target = if request.options.model_id.starts_with("chatgpt:") {
        Target::ChatGpt(chatgpt::resolve(c, &request.options.model_id)?)
    } else {
        Target::Cloud(cloud_summary::find(c, &request.options.model_id)?)
    };
    let rows = source_rows(c, request)?;
    let template = request.options.template(c)?;
    let detail = request.options.detail_level;
    let model = target.info(detail);
    let mut stmt = c.prepare(
        "SELECT id, display_name FROM speakers WHERE meeting_id = ?1 AND display_name IS NOT NULL",
    )?;
    let names: HashMap<String, String> = stmt
        .query_map([&request.meeting_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut aliases = Vec::new();
    let mut legend =
        String::from("\n逐字稿欄位中的講者代號如下。若要提到講者，使用清單中的完整名稱或代號。\n");
    let ids = distinct_speaker_ids(
        rows.iter()
            .filter(|row| !row.text.trim().is_empty())
            .filter_map(|row| row.speaker.as_ref()),
    );
    for (index, id) in ids.iter().enumerate() {
        use std::fmt::Write as _;
        let pseudonym = alias(index);
        let display = names
            .get(id.as_str())
            .filter(|name| !name.trim().is_empty());
        let label = if anonymize {
            &pseudonym
        } else {
            display.unwrap_or(&pseudonym)
        };
        let _ = writeln!(legend, "{}: {}", index + 1, json!(label));
        if anonymize && let Some(display) = display {
            aliases.push((pseudonym, display.clone()));
        }
    }
    let mut outbound = rows.clone();
    let mut prompt_template = template.definition.clone();
    if !aliases.is_empty() {
        let redactions: Vec<_> = aliases
            .iter()
            .map(|(alias, name)| (name.clone(), alias.clone()))
            .collect();
        for row in &mut outbound {
            row.text = swap_names(&row.text, &redactions);
        }
        for section in &mut prompt_template.sections {
            section.title = swap_names(&section.title, &redactions);
            section.instruction = swap_names(&section.instruction, &redactions);
        }
    }
    let schema = schema(&template.definition, detail);
    let (prompt, chunks) = plan_with_limits(
        &outbound,
        &prompt_template,
        detail,
        model.context,
        model.output,
        &legend,
        schema.to_string().len(),
    )?;
    if chunks.is_empty() {
        return Err(AppError::coded(
            "SUMMARY_EMPTY_TRANSCRIPT",
            "逐字稿沒有可供摘要的文字",
        ));
    }
    let payload = json!({
        "meetingId": request.meeting_id, "versionId": request.version_id, "model": request.options.model_id,
        "revision": model.revision, "template": template, "detail": detail, "anonymize": anonymize,
        "rows": rows, "prompt": prompt, "aliases": aliases, "schema": schema,
        "inputs": chunks.iter().map(|chunk| chunk.input.as_str()).collect::<Vec<_>>(),
    });
    let fingerprint = hex::encode(Sha256::digest(payload.to_string()));
    Ok(Prepared {
        target,
        template,
        rows,
        prompt,
        chunks,
        schema,
        aliases,
        fingerprint,
    })
}

pub fn preview(
    c: &Connection,
    request: &SummaryRequest,
    anonymize_speakers: bool,
) -> AppResult<Preview> {
    let prepared = prepare(c, request, anonymize_speakers)?;
    let prompt_chars =
        prepared.prompt.chars().count() + prepared.schema.to_string().chars().count();
    let estimated_chars = prepared
        .chunks
        .iter()
        .map(|chunk| chunk.input.chars().count() + prompt_chars)
        .sum();
    let model = prepared.target.info(request.options.detail_level);
    Ok(Preview {
        service: model.name.into(),
        endpoint: model.endpoint.into(),
        account_label: model.account_label.map(str::to_owned),
        estimated_chars,
        confirmation: Confirmation {
            fingerprint: prepared.fingerprint,
            anonymize_speakers,
        },
    })
}

pub fn enqueue(
    db: &Db,
    jobs: &JobQueue,
    mut request: SummaryRequest,
    approval: Confirmation,
) -> AppResult<crate::jobs::JobView> {
    db.with(|c| {
        request.options.freeze_template(c)?;
        let prepared = prepare(c, &request, approval.anonymize_speakers)?;
        if prepared.fingerprint != approval.fingerprint {
            return Err(consent_required());
        }
        Ok(())
    })?;
    // Cloud model IDs are independent of the local model catalog and its FK.
    let mut value = json!(request);
    value["cloudApproval"] = json!(approval);
    jobs.enqueue(JobKind::Summarize, Some(&request.meeting_id), None, &value)
}

pub(super) fn run(
    db: &Arc<Db>,
    ctx: &JobContext,
    request: &SummaryRequest,
    approval: &Confirmation,
) -> AppResult<()> {
    if ctx.meeting_id.as_deref() != Some(&request.meeting_id)
        || ctx.model_id.is_some()
        || request.options.template_snapshot.is_none()
    {
        return Err(consent_required());
    }
    let run = db.with(|c| {
        let exists: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM summaries WHERE id = ?1)",
            [&ctx.id],
            |r| r.get(0),
        )?;
        if exists {
            return Ok(None);
        }
        let prepared = prepare(c, request, approval.anonymize_speakers)?;
        if prepared.fingerprint != approval.fingerprint {
            return Err(consent_required());
        }
        let session = prepared.target.session(db)?;
        Ok(Some((prepared, session)))
    })?;
    let Some((prepared, session)) = run else {
        return Ok(());
    };
    let detail = request.options.detail_level;
    let model = prepared.target.info(detail);
    let mut completed: Vec<ModelOutput> = ctx
        .checkpoint
        .as_ref()
        .filter(|value| value["fingerprint"] == approval.fingerprint)
        .and_then(|value| serde_json::from_value(value["completed"].clone()).ok())
        .unwrap_or_default();
    completed.truncate(prepared.chunks.len());
    for (index, chunk) in prepared.chunks.iter().enumerate().skip(completed.len()) {
        ctx.check_cancelled()?;
        ctx.progress(
            "summary_generate",
            Some(index as f64 / prepared.chunks.len() as f64),
        );
        let output = session.generate(
            &prepared.prompt,
            &chunk.input,
            prepared.schema.clone(),
            model.context,
            model.output,
            ctx.cancel_flag(),
        )?;
        let parsed = parse(&output, &prepared.template.definition, detail)
            .map_err(|_| AppError::coded("CLOUD_RESPONSE", "雲端模型未傳回有效的摘要 JSON"))?;
        completed.push(parsed);
        ctx.save_checkpoint(&json!({"fingerprint": approval.fingerprint, "completed": completed}))?;
    }
    let mut combined = Combined::default();
    combined.stats.chunks = prepared.chunks.len();
    combined.stats.cloud_service = Some(model.name.into());
    for (mut output, chunk) in completed.into_iter().zip(&prepared.chunks) {
        for item in &mut output.items {
            item.text = swap_names(&item.text, &prepared.aliases);
        }
        combined.include(output, chunk);
    }
    if combined.sections.is_empty() {
        return Err(AppError::coded(
            "SUMMARY_NO_SOURCES",
            "模型未產生含有效來源的摘要，請重新產生",
        ));
    }
    ctx.progress("summary_save", Some(0.99));
    db.with(|c| {
        ctx.check_cancelled()?;
        save(
            c,
            &ctx.id,
            request,
            model.model,
            &prepared.rows,
            &combined,
            &prepared.template,
        )?;
        // Successful summaries already store the validated result.
        if let Err(error) = crate::jobs::write_checkpoint(c, &ctx.id, &Value::Null) {
            tracing::warn!(
                code = error.code(),
                "could not clear cloud summary checkpoint"
            );
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_summary::tests::{reply, server};
    use std::time::{Duration, Instant};

    fn fixture(endpoint: &str, text: &str) -> (Arc<Db>, SummaryRequest) {
        let db = Arc::new(Db::open_in_memory().unwrap());
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO meetings (id, title, meeting_date) VALUES ('m','Fixture','2026-12-15');
                 INSERT INTO transcript_versions(id, meeting_id, version_no, source, is_current)
                 VALUES ('v','m',1,'asr',1);
                 INSERT INTO speakers(id, meeting_id, label, display_name)
                 VALUES ('s','m','A','王小明');",
            )?;
            c.execute(
                "INSERT INTO transcript_segments(id, version_id, seq, speaker_id, start_ms, end_ms, raw_text)
                 VALUES ('seg','v',1,'s',0,1000,?1)", [text],
            )?;
            c.execute(
                "INSERT INTO cloud_summary_models (id, name, provider, endpoint, model, context, output, revision)
                 VALUES ('cloud-fixture','Fixture','open_ai',?1,'test-model',4096,256,'revision')", [endpoint],
            )?;
            Ok(())
        }).unwrap();
        (
            db,
            SummaryRequest {
                meeting_id: "m".into(),
                version_id: "v".into(),
                options: SummaryOptions {
                    model_id: "cloud-fixture".into(),
                    ..Default::default()
                },
            },
        )
    }

    #[test]
    fn confirmation_changes_with_names_content_endpoint_and_settings() {
        let (db, request) = fixture("https://example.test/v1/chat/completions", "王小明說確認");
        db.with(|c| {
            let hidden = prepare(c, &request, true)?;
            let visible = prepare(c, &request, false)?;
            assert!(!hidden.prompt.contains("王小明"));
            assert!(!hidden.chunks[0].input.contains("王小明"));
            assert!(hidden.chunks[0].input.contains("【講者 A】"));
            assert!(visible.prompt.contains("王小明"));
            assert!(visible.chunks[0].input.contains("王小明"));
            assert_ne!(hidden.fingerprint, visible.fingerprint);

            c.execute("UPDATE cloud_summary_models SET revision='replaced', endpoint='https://other.test/v1/chat/completions'", [])?;
            let other = prepare(c, &request, true)?;
            assert_ne!(hidden.fingerprint, other.fingerprint);
            c.execute("UPDATE transcript_segments SET edited_text='更新過的內容'", [])?;
            assert_ne!(other.fingerprint, prepare(c, &request, true)?.fingerprint);
            assert_eq!(swap_names("【講者 A】與【講者 AA】", &[("【講者 A】".into(), "王".into()), ("【講者 AA】".into(), "林".into())]), "王與林");
            Ok(())
        }).unwrap();
        // A cloud model passes the shape check; the database check needs the consent.
        let auto_summary = crate::meetings::TranscribeOptions {
            language: "zh".into(),
            auto_summary: Some(request.options.clone()),
            ..Default::default()
        };
        auto_summary.validate(None).unwrap();
        db.with(|c| {
            let mut options = request.options.clone();
            assert_eq!(options.prepare_auto(c).unwrap_err().code(), "CLOUD_CONSENT_REQUIRED");
            crate::db::settings::set(c, AUTO_CONSENT_KEY, &json!(true))?;
            options.prepare_auto(c)?;
            assert!(options.template_snapshot.is_some());
            options.model_id = "missing".into();
            assert!(options.prepare_auto(c).is_err());
            Ok(())
        }).unwrap();
    }

    #[test]
    fn automatic_cloud_summary_confirms_when_it_runs_and_needs_the_consent() {
        const ONE: &str = r#"{"choices":[{"finish_reason":"stop","message":{"content":"{\"items\":[{\"kind\":\"decision\",\"text\":\"同意\",\"source_segment_ids\":[1]}]}"}}]}"#;
        let (endpoint, server) = server(vec![reply(200, ONE)]);
        let (db, mut request) = fixture(&endpoint, "王小明說確認");
        db.with(|c| request.options.freeze_template(c)).unwrap();
        let mut params = json!(request);
        params["cloudAuto"] = json!(true);
        let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
        queue.register(JobKind::Summarize, Arc::new(SummaryJob(db.clone(), Arc::default())));
        queue.start();

        let job = queue.enqueue(JobKind::Summarize, Some("m"), None, &params).unwrap();
        wait_for(&queue, &job.id, "failed");
        assert_eq!(queue.get(&job.id).unwrap().error_code.as_deref(), Some("CLOUD_CONSENT_REQUIRED"));

        db.with(|c| crate::db::settings::set(c, AUTO_CONSENT_KEY, &json!(true))).unwrap();
        // Edits after queuing are what gets sent: the consent is not tied to a snapshot.
        db.with(|c| { c.execute("UPDATE transcript_segments SET edited_text='改過的內容'", [])?; Ok(()) }).unwrap();
        queue.retry(&job.id).unwrap();
        wait_for(&queue, &job.id, "succeeded");
        let requests = server.join().unwrap();
        assert!(requests[0].body.to_string().contains("改過的內容"));
        db.with(|c| {
            assert_eq!(get(c, "m", None)?.unwrap().version.cloud_service.as_deref(), Some("Fixture"));
            Ok(())
        }).unwrap();
        queue.shutdown();
    }

    #[test]
    fn stale_confirmation_is_rejected_before_queuing() {
        let (db, request) = fixture("https://example.test/v1/chat/completions", "舊內容");
        let approval = db
            .with(|c| Ok(preview(c, &request, true)?.confirmation))
            .unwrap();
        db.with(|c| {
            c.execute("UPDATE transcript_segments SET edited_text='新內容'", [])?;
            Ok(())
        })
        .unwrap();
        let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
        assert_eq!(
            enqueue(&db, &queue, request, approval).unwrap_err().code(),
            "CLOUD_CONSENT_REQUIRED"
        );
        assert!(queue.list().unwrap().is_empty());
    }

    fn wait_for(queue: &JobQueue, id: &str, status: &str) {
        let begin = Instant::now();
        loop {
            let job = queue.get(id).unwrap();
            if job.status == status {
                break;
            }
            assert!(
                begin.elapsed() < Duration::from_secs(8),
                "{} {:?}",
                job.status,
                job.error_code
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn cloud_summary_resumes_batches_and_saves_validated_references_and_service() {
        const ONE: &str = r#"{"choices":[{"finish_reason":"stop","message":{"content":"{\"items\":[{\"kind\":\"decision\",\"text\":\"【講者 A】同意\",\"source_segment_ids\":[1,99]}]}"}}]}"#;
        const EMPTY: &str =
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"{\"items\":[]}"}}]}"#;
        let (endpoint, server) = server(vec![reply(200, ONE), reply(401, "{}"), reply(200, EMPTY)]);
        let (db, request) = fixture(&endpoint, &format!("王小明 {}", "A".repeat(2100)));
        let approval = db
            .with(|c| {
                assert_eq!(prepare(c, &request, true)?.chunks.len(), 2);
                Ok(preview(c, &request, true)?.confirmation)
            })
            .unwrap();
        let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
        queue.register(
            JobKind::Summarize,
            Arc::new(SummaryJob(db.clone(), Arc::default())),
        );
        queue.start();
        let job = enqueue(&db, &queue, request, approval).unwrap();
        wait_for(&queue, &job.id, "failed");
        assert_eq!(
            queue.get(&job.id).unwrap().error_code.as_deref(),
            Some("CLOUD_AUTH")
        );
        queue.retry(&job.id).unwrap();
        wait_for(&queue, &job.id, "succeeded");
        let requests = server.join().unwrap();
        assert_eq!(requests[1].body, requests[2].body);
        assert_ne!(requests[0].body, requests[2].body);
        assert!(
            requests
                .iter()
                .all(|request| !request.body.to_string().contains("王小明"))
        );
        db.with(|c| {
            let result = get(c, "m", None)?.unwrap();
            assert_eq!(result.version.cloud_service.as_deref(), Some("Fixture"));
            assert_eq!(result.stats.discarded_references, 1);
            assert_eq!(result.sections[0].items[0].text, "王小明同意");
            assert_eq!(result.sections[0].items[0].citations[0].segment_id, "seg");
            let job_json: String = c.query_row(
                "SELECT params_json FROM processing_jobs WHERE id = ?1",
                [&job.id],
                |r| r.get(0),
            )?;
            assert!(!job_json.contains("王小明"));
            assert!(!job_json.contains(&endpoint));
            Ok(())
        })
        .unwrap();
        queue.shutdown();
    }
}
