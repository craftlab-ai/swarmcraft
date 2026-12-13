//! Voice-to-Coordinator module: pure-Rust PCM/WAV encoding + pluggable speech-to-text
//! backends (OpenAI/Groq Whisper API, Gemini Audio API, or local Whisper feature)
//! wired directly to the Swarm Message Board (`@coordinator`).

use crate::board::MessageBoard;
use crate::error::{Result, SwarmError};
use crate::models::BoardMessage;
use async_trait::async_trait;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

/// Mono 16-bit PCM audio clip captured from microphone or imported for transcription.
#[derive(Debug, Clone)]
pub struct AudioClip {
    pub sample_rate_hz: u32,
    pub samples: Vec<i16>,
}

impl AudioClip {
    pub fn new(sample_rate_hz: u32, samples: Vec<i16>) -> Self {
        Self {
            sample_rate_hz,
            samples,
        }
    }

    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate_hz == 0 {
            return 0;
        }
        (self.samples.len() as u64 * 1000) / self.sample_rate_hz as u64
    }

    /// Encodes the PCM buffer into a standard RIFF/WAVE (PCM 16-bit mono) byte vector
    /// in pure Rust without external C libraries.
    pub fn to_wav_bytes(&self) -> Vec<u8> {
        let num_channels: u16 = 1;
        let bits_per_sample: u16 = 16;
        let byte_rate: u32 = self.sample_rate_hz * num_channels as u32 * (bits_per_sample as u32 / 8);
        let block_align: u16 = num_channels * (bits_per_sample / 8);
        let data_size: u32 = (self.samples.len() * 2) as u32;
        let riff_size: u32 = 36 + data_size;

        let mut buf = Vec::with_capacity(44 + data_size as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_size.to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&num_channels.to_le_bytes());
        buf.extend_from_slice(&self.sample_rate_hz.to_le_bytes());
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&bits_per_sample.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_size.to_le_bytes());
        for s in &self.samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        buf
    }
}

/// Output of a speech-to-text backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptionResult {
    pub text: String,
    pub language: Option<String>,
    pub duration_ms: u64,
    pub backend: String,
}

/// Pluggable speech-to-text backend trait.
#[async_trait]
pub trait VoiceTranscriber: Send + Sync {
    async fn transcribe(&self, clip: &AudioClip) -> Result<TranscriptionResult>;
}

/// OpenAI / Groq compatible Whisper HTTP transcription client.
pub struct OpenAiWhisperTranscriber {
    endpoint: String,
    api_key: String,
    model: String,
    language: Option<String>,
    http: reqwest::Client,
}

impl OpenAiWhisperTranscriber {
    pub fn new(
        api_key: impl Into<String>,
        model: impl Into<String>,
        language: Option<String>,
    ) -> Self {
        Self::with_endpoint(
            "https://api.openai.com/v1/audio/transcriptions",
            api_key,
            model,
            language,
        )
    }

    pub fn with_endpoint(
        endpoint: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            api_key: api_key.into(),
            model: model.into(),
            language,
            http: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl VoiceTranscriber for OpenAiWhisperTranscriber {
    async fn transcribe(&self, clip: &AudioClip) -> Result<TranscriptionResult> {
        let wav = clip.to_wav_bytes();
        let file_part = reqwest::multipart::Part::bytes(wav)
            .file_name("voice.wav")
            .mime_str("audio/wav")
            .map_err(|e| SwarmError::Voice(e.to_string()))?;

        let mut form = reqwest::multipart::Form::new()
            .text("model", self.model.clone())
            .part("file", file_part);
        if let Some(lang) = &self.language {
            form = form.text("language", lang.clone());
        }

        let resp = self
            .http
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .multipart(form)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(SwarmError::Voice(format!(
                "whisper API failed ({}): {}",
                status, body
            )));
        }
        let parsed: Value = serde_json::from_str(&body)?;
        let text = parsed
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        Ok(TranscriptionResult {
            text,
            language: self.language.clone(),
            duration_ms: clip.duration_ms(),
            backend: format!("whisper:{}", self.model),
        })
    }
}

/// Google Gemini inline audio transcription client.
pub struct GeminiAudioTranscriber {
    api_key: String,
    model: String,
    http: reqwest::Client,
}

impl GeminiAudioTranscriber {
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: model.into(),
            http: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl VoiceTranscriber for GeminiAudioTranscriber {
    async fn transcribe(&self, clip: &AudioClip) -> Result<TranscriptionResult> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(clip.to_wav_bytes());
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}",
            self.model, self.api_key
        );
        let payload = json!({
            "contents": [{
                "parts": [
                    { "text": "Transcribe the spoken audio verbatim. Return only the transcription text." },
                    { "inline_data": { "mime_type": "audio/wav", "data": b64 } }
                ]
            }]
        });

        let resp = self.http.post(url).json(&payload).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(SwarmError::Voice(format!(
                "gemini audio API failed ({}): {}",
                status, body
            )));
        }
        let parsed: Value = serde_json::from_str(&body)?;
        let text = parsed
            .pointer("/candidates/0/content/parts/0/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        Ok(TranscriptionResult {
            text,
            language: None,
            duration_ms: clip.duration_ms(),
            backend: format!("gemini:{}", self.model),
        })
    }
}

/// Bridges captured user voice directly into the Swarm Message Board targeting `@coordinator`.
pub struct VoiceCoordinatorBridge {
    transcriber: Arc<dyn VoiceTranscriber>,
}

impl VoiceCoordinatorBridge {
    pub fn new(transcriber: Arc<dyn VoiceTranscriber>) -> Self {
        Self { transcriber }
    }

    /// Transcribes `clip` and posts the resulting instruction to `main` mentioning `@coordinator`.
    pub async fn send_voice_to_coordinator(
        &self,
        board: &MessageBoard,
        clip: &AudioClip,
    ) -> Result<(TranscriptionResult, BoardMessage)> {
        let transcription = self.transcriber.transcribe(clip).await?;
        if transcription.text.trim().is_empty() {
            return Err(SwarmError::Voice("empty transcription result".into()));
        }
        let text = format!("@coordinator [voice] {}", transcription.text.trim());
        let msg = board.post_message(Some("main"), "user", &text)?;
        Ok((transcription, msg))
    }
}
