//! MAI-Transcribe through OpenRouter, falling back to Groq.

use crate::log::log;
use base64::Engine;
use reqwest::blocking::{multipart, Client};
use std::time::Duration;

pub const PRIMARY: &str = "microsoft/mai-transcribe-2.5";
// Long audio gets the client's full timeout; a short clip should fail over fast.
const GROQ: [&str; 2] = ["whisper-large-v3-turbo", "whisper-large-v3"];

pub fn client() -> Client {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("HTTP client")
}

/// Returns the text and the model that produced it.
/// A short clip should fail over fast; long audio needs time to upload and run.
fn limit(wav: &[u8]) -> Duration {
    let seconds = wav.len() as u64 / 32_000; // 16 kHz, 16-bit mono
    Duration::from_secs((5 + seconds / 5).min(60))
}

pub fn transcribe(
    client: &Client,
    wav: &[u8],
    terms: &[String],
    openrouter: Option<&str>,
    groq: Option<&str>,
) -> Result<(String, &'static str), String> {
    let mut errors = Vec::new();
    if let Some(key) = openrouter {
        match mai(client, wav, key, terms) {
            Ok(text) => return Ok((text, PRIMARY)),
            Err(error) => errors.push(format!("{PRIMARY}: {error}")),
        }
    }
    if let Some(key) = groq {
        for model in GROQ {
            match whisper(client, wav, key, model, terms) {
                Ok(text) => {
                    // A working backup must not hide why the first choice failed.
                    if !errors.is_empty() {
                        log!("backup used: {}", errors.join("; "));
                    }
                    return Ok((text, model));
                }
                Err(error) => errors.push(format!("{model}: {error}")),
            }
        }
    }
    if errors.is_empty() {
        return Err("No API key saved".into());
    }
    Err(errors.join("; "))
}

fn read(response: reqwest::Result<reqwest::blocking::Response>) -> Result<String, String> {
    let response = response.map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if status.is_success() {
        Ok(body)
    } else {
        Err(format!("{status} {}", body.chars().take(200).collect::<String>()))
    }
}

fn mai(client: &Client, wav: &[u8], key: &str, terms: &[String]) -> Result<String, String> {
    let data = base64::engine::general_purpose::STANDARD.encode(wav);
    let body = read(
        client
            .post("https://openrouter.ai/api/v1/audio/transcriptions")
            .bearer_auth(key)
            .timeout(limit(wav))
            .json(&serde_json::json!({
                "model": PRIMARY,
                "input_audio": { "data": data, "format": "wav" },
                "keyterms": terms
            }))
            .send(),
    )?;
    let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    value["text"]
        .as_str()
        .map(|text| text.trim().to_string())
        .ok_or_else(|| "No transcript returned".into())
}

fn whisper(client: &Client, wav: &[u8], key: &str, model: &str, terms: &[String]) -> Result<String, String> {
    let file = multipart::Part::bytes(wav.to_vec())
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .map_err(|e| e.to_string())?;
    let mut form = multipart::Form::new()
        .text("model", model.to_string())
        .text("response_format", "text")
        .part("file", file);
    if !terms.is_empty() {
        form = form.text("prompt", terms.join(", "));
    }
    read(
        client
            .post("https://api.groq.com/openai/v1/audio/transcriptions")
            .bearer_auth(key)
            .timeout(limit(wav))
            .multipart(form)
            .send(),
    )
    .map(|text| text.trim().to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_clips_give_up_quickly() {
        assert_eq!(super::limit(&vec![0; 32_000 * 4]).as_secs(), 5);
        assert_eq!(super::limit(&vec![0; 32_000 * 300]).as_secs(), 60);
    }
}
