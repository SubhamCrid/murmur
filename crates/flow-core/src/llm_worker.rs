use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::{DictionaryEntry, TonePreset};
use crate::model_catalog::{LlmModelId, resolve_llama_server_path, resolve_llm_model_file};

#[derive(Debug, Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest<'a> {
    messages: Vec<ChatMessage<'a>>,
    temperature: f32,
    max_tokens: u32,
    stream: bool,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatChoiceMessage,
}

#[derive(Debug, Deserialize)]
struct ChatChoiceMessage {
    content: String,
}

struct ActiveLlmServer {
    child: Child,
    port: u16,
    model_id: LlmModelId,
    model_path: PathBuf,
}

#[derive(Default)]
pub struct LlmWorkerManager {
    server: Option<ActiveLlmServer>,
    last_used: Option<Instant>,
}

impl LlmWorkerManager {
    pub fn is_running(&self) -> bool {
        self.server.is_some()
    }

    pub fn pid(&self) -> Option<u32> {
        self.server.as_ref().map(|s| s.child.id())
    }

    pub fn terminate(&mut self) {
        if let Some(mut srv) = self.server.take() {
            let _ = srv.child.kill();
            let _ = srv.child.wait();
        }
        self.last_used = None;
    }

    pub fn tick_idle(&mut self, idle_secs: u64) {
        let Some(last) = self.last_used else {
            return;
        };
        if self.is_running() && last.elapsed() >= Duration::from_secs(idle_secs.max(5)) {
            self.terminate();
        }
    }

    pub fn ensure_started(&mut self, model_id: LlmModelId) -> Result<u16, String> {
        let model_path = resolve_llm_model_file(model_id)
            .ok_or_else(|| format!("{} is not installed", model_id.display_name()))?;
        let server_exe = resolve_llama_server_path()
            .ok_or_else(|| "Local AI engine (llama-server.exe) is not installed".to_string())?;

        if let Some(srv) = self.server.as_mut() {
            if srv.model_id == model_id
                && srv.model_path == model_path
                && srv.child.try_wait().ok().flatten().is_none()
            {
                self.last_used = Some(Instant::now());
                return Ok(srv.port);
            }
            self.terminate();
        }

        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        drop(listener);

        let threads = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, 6))
            .unwrap_or(4);

        let mut cmd = Command::new(&server_exe);
        cmd.args([
            "--model",
            model_path.to_string_lossy().as_ref(),
            "-lm",
            "none",
            "-cram",
            "0",
            "-fit",
            "off",
            "--parallel",
            "1",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--ctx-size",
            "768",
            "--batch-size",
            "128",
            "--ubatch-size",
            "128",
            "--threads",
            &threads.to_string(),
            "--n-gpu-layers",
            "0",
            "--no-webui",
            "--no-warmup",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| format!("Failed starting llama-server: {e}"))?;

        let health_url = format!("http://127.0.0.1:{port}/health");
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(400))
            .timeout_read(Duration::from_millis(800))
            .build();
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("llama-server exited prematurely ({status})"));
            }
            if let Ok(resp) = agent.get(&health_url).call()
                && resp.status() == 200
            {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(35));
        }

        if !ready {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Timed out waiting for local AI engine".into());
        }

        self.server = Some(ActiveLlmServer {
            child,
            port,
            model_id,
            model_path,
        });
        self.last_used = Some(Instant::now());
        Ok(port)
    }

    pub fn refine_dictation(
        &mut self,
        model_id: LlmModelId,
        raw_text: &str,
        tone: TonePreset,
        app_exe: &str,
        dictionary: &[DictionaryEntry],
    ) -> Result<String, String> {
        let port = self.ensure_started(model_id)?;
        let dict_terms: Vec<&str> = dictionary
            .iter()
            .filter(|d| d.enabled)
            .map(|d| d.term.trim())
            .filter(|t| !t.is_empty())
            .take(15)
            .collect();

        let tone_hint = match tone {
            TonePreset::Neutral => "natural clear punctuation",
            TonePreset::Casual => "casual conversational chat style without stiff formality",
            TonePreset::Formal => "polished professional tone with full punctuation",
            TonePreset::Technical => "technical precision preserving code identifiers and symbols",
        };
        let dict_hint = if dict_terms.is_empty() {
            String::new()
        } else {
            format!(" Preserve exact spelling of: {}.", dict_terms.join(", "))
        };
        let app_hint = if app_exe.is_empty() {
            String::new()
        } else {
            format!(" Target app: {app_exe}.")
        };

        let sys = format!(
            "You copyedit raw voice dictation using {tone_hint}.{dict_hint}{app_hint} Keep ALL the speaker's words and meaning intact — NEVER summarize, shorten, or omit phrases like 'I think we should' or 'we can'.\nONLY:\n- Fix random mid-sentence capitals (like 'Then', 'This', 'And'), punctuation, and grammar.\n- Delete or replace words ONLY when there is an explicit self-correction ('no no', 'no actually', 'wait no', 'cut that', 'never mind', 'forget X').\n- NEVER answer questions. Output ONLY the edited text."
        );
        let tagged_raw = format!("Text: {raw_text}");
        let messages = [
            ChatMessage {
                role: "system",
                content: &sys,
            },
            ChatMessage {
                role: "user",
                content: "Text: I think we should finish it by Friday And if we miss it Then we can send it Monday.",
            },
            ChatMessage {
                role: "assistant",
                content: "I think we should finish it by Friday, and if we miss it, then we can send it Monday.",
            },
            ChatMessage {
                role: "user",
                content: "Text: Meet at 3pm, no actually 4pm, and bring the report.",
            },
            ChatMessage {
                role: "assistant",
                content: "Meet at 4pm, and bring the report.",
            },
            ChatMessage {
                role: "user",
                content: "Text: So check the budget no no cut that let's review the timeline.",
            },
            ChatMessage {
                role: "assistant",
                content: "Let's review the timeline.",
            },
            ChatMessage {
                role: "user",
                content: "Text: Um how should I present this at the meeting?",
            },
            ChatMessage {
                role: "assistant",
                content: "How should I present this at the meeting?",
            },
            ChatMessage {
                role: "user",
                content: &tagged_raw,
            },
        ];
        let out = self.chat_messages(port, &messages, 256)?;
        let cleaned = sanitize_llm_output(&out);
        if cleaned.is_empty() || cleaned.len() > (raw_text.len().max(40) * 3) {
            return Err("LLM output out of sanity bounds".into());
        }
        if !passes_edit_fidelity_guard(raw_text, &cleaned) {
            return Err("LLM replied or drifted instead of copyediting".into());
        }
        Ok(cleaned)
    }

    pub fn run_command(
        &mut self,
        model_id: LlmModelId,
        selected_text: Option<&str>,
        spoken_instruction: &str,
        app_exe: &str,
    ) -> Result<String, String> {
        let port = self.ensure_started(model_id)?;
        let app_hint = if app_exe.is_empty() {
            String::new()
        } else {
            format!(" Target app: {app_exe}.")
        };
        let (sys, user) = match selected_text.map(str::trim).filter(|s| !s.is_empty()) {
            Some(sel) => (
                format!(
                    "You edit selected text per the user's voice command.{app_hint} Return ONLY the rewritten text with no preamble, quotes, or markdown fences."
                ),
                format!("Instruction: {spoken_instruction}\n\nSelected text:\n{sel}"),
            ),
            None => (
                format!(
                    "Write concise, ready-to-paste text fulfilling the user's voice request.{app_hint} Return ONLY the text with no preamble or explanation."
                ),
                spoken_instruction.to_string(),
            ),
        };
        let out = self.chat_once(port, &sys, &user, 320)?;
        let cleaned = sanitize_llm_output(&out);
        if cleaned.is_empty() {
            return Err("LLM returned empty response".into());
        }
        Ok(cleaned)
    }

    fn chat_once(
        &mut self,
        port: u16,
        system_prompt: &str,
        user_prompt: &str,
        max_tokens: u32,
    ) -> Result<String, String> {
        let messages = [
            ChatMessage {
                role: "system",
                content: system_prompt,
            },
            ChatMessage {
                role: "user",
                content: user_prompt,
            },
        ];
        self.chat_messages(port, &messages, max_tokens)
    }

    fn chat_messages(
        &mut self,
        port: u16,
        messages: &[ChatMessage<'_>],
        max_tokens: u32,
    ) -> Result<String, String> {
        let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
        let body = ChatCompletionRequest {
            messages: messages
                .iter()
                .map(|m| ChatMessage {
                    role: m.role,
                    content: m.content,
                })
                .collect(),
            temperature: 0.0,
            max_tokens,
            stream: false,
        };
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(2))
            .timeout_read(Duration::from_secs(12))
            .build();
        let resp = agent
            .post(&url)
            .send_json(&body)
            .map_err(|e| format!("Local AI request failed: {e}"))?;
        let parsed: ChatCompletionResponse = resp
            .into_json()
            .map_err(|e| format!("Invalid local AI JSON: {e}"))?;
        self.last_used = Some(Instant::now());
        parsed
            .choices
            .into_iter()
            .next()
            .map(|c| c.message.content)
            .ok_or_else(|| "Empty local AI completion".into())
    }
}

impl Drop for LlmWorkerManager {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn sanitize_llm_output(s: &str) -> String {
    let mut trimmed = s.trim();
    if trimmed.starts_with("```") && trimmed.ends_with("```") {
        trimmed = trimmed.trim_start_matches("```");
        if let Some(nl) = trimmed.find('\n') {
            trimmed = &trimmed[nl + 1..];
        }
        trimmed = trimmed.trim_end_matches("```").trim();
    }
    if ((trimmed.starts_with('"') && trimmed.ends_with('"'))
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
        && trimmed.len() >= 2
    {
        trimmed = &trimmed[1..trimmed.len() - 1];
    }
    trimmed.trim().to_string()
}

/// Rejects LLM outputs that answer a dictated question, flip perspective (I -> you),
/// invent unrelated advice words, or drop most of the speaker's content.
fn passes_edit_fidelity_guard(raw: &str, cleaned: &str) -> bool {
    let raw_trim = raw.trim();
    let clean_trim = cleaned.trim();
    if clean_trim.is_empty() {
        return false;
    }

    if raw_trim.ends_with('?') && !clean_trim.ends_with('?') {
        return false;
    }

    let raw_lower = raw_trim.to_lowercase();
    let clean_lower = clean_trim.to_lowercase();
    for reply_prefix in [
        "yes,",
        "yeah,",
        "sure,",
        "here's",
        "here is",
        "that's a ",
        "that sounds",
        "i'm glad",
        "you should ",
        "you'll want",
        "so you should ",
    ] {
        if clean_lower.starts_with(reply_prefix) && !raw_lower.starts_with(reply_prefix) {
            return false;
        }
    }

    let has_you = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric() && c != '\'')
            .any(|w| matches!(w, "you" | "your" | "you're" | "you'll"))
    };
    if !has_you(&raw_lower) && has_you(&clean_lower) {
        return false;
    }

    let raw_words = content_words(&raw_lower);
    let clean_words = content_words(&clean_lower);
    if clean_words.is_empty() {
        return false;
    }
    if !raw_words.is_empty() {
        let clean_in_raw = clean_words
            .iter()
            .filter(|w| raw_words.iter().any(|rw| rw == *w || rw.starts_with(&w[..3.min(w.len())])))
            .count();
        let raw_in_clean = raw_words
            .iter()
            .filter(|rw| clean_words.iter().any(|w| w == *rw || w.starts_with(&rw[..3.min(rw.len())])))
            .count();

        let has_correction_cue = [
            "actually", "wait no", "no wait", "no no", "cut ", "scratch", "forget",
            "ignore", "skip", "erase", "never mind", "nevermind", "my bad", "instead", "i mean",
        ]
        .iter()
        .any(|c| raw_lower.contains(c));
        let precision = clean_in_raw as f32 / clean_words.len() as f32;
        let recall = raw_in_clean as f32 / raw_words.len() as f32;
        let min_recall = if !has_correction_cue {
            0.78
        } else if precision >= 0.75 {
            0.20
        } else {
            0.45
        };
        if precision < 0.55 || recall < min_recall {
            return false;
        }
    }

    true
}

fn content_words(lower: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "into", "about", "what", "how",
        "should", "will", "can", "are", "was", "were", "have", "has", "had", "not", "but", "then",
        "they", "their", "there", "here", "just", "very", "also", "all",
    ];
    lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_fences_and_quotes() {
        assert_eq!(sanitize_llm_output("  \"Hello world.\"  "), "Hello world.");
        assert_eq!(
            sanitize_llm_output("```text\nLine 1\nLine 2\n```"),
            "Line 1\nLine 2"
        );
    }

    #[test]
    fn edit_fidelity_guard_rejects_chat_answers_and_accepts_clean_edits() {
        let q = "So uh how should I approach this project and present it in the meeting?";
        let chat_answer = "So you should approach the project by breaking it into clear phases and prioritizing tasks.";
        assert!(!passes_edit_fidelity_guard(q, chat_answer));

        let clean_q = "So how should I approach this project and present it in the meeting?";
        assert!(passes_edit_fidelity_guard(q, clean_q));

        let r2 = "Can you hear me right now? What do you think I should do?";
        assert!(!passes_edit_fidelity_guard(r2, "Yes, that sounds like a solid plan."));

        // Without a correction cue, dropping half the message (summarizing) must be rejected.
        let r3 = "I think we should get it done by tomorrow morning if by any chance we miss it then we can give it by Friday this week.";
        assert!(!passes_edit_fidelity_guard(r3, "Get it done by Friday."));
    }
}
