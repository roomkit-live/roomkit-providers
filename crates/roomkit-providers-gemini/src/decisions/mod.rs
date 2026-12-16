//! The Gemini Decisions API on the Developer API.
mod wire;

use crate::{
    endpoint::{DEVELOPER_API, KEY_HEADER},
    provider,
};
use reqwest::header::HeaderName;
use roomkit_ai::classifiers::{Answers, ClassifierError, Questions};
use roomkit_providers_client::{
    Client, Exit, Failure, Timeouts, decisions,
    failure::{MESSAGE_LIMIT, told},
};
use serde_json::Value;

/// Gemini Decision 2 by default. Supply the API key explicitly.
pub type GeminiClassifier = decisions::DecisionClassifier<GeminiDecisions>;
/// Model, deadline and optional shared client for [`GeminiClassifier`].
pub type GeminiClassifierOptions = decisions::Options<GeminiDecisions>;
/// A reusable Gemini Decisions connection pool.
pub type GeminiDecisionClient = decisions::DecisionClient<GeminiDecisions>;

#[derive(Debug)]
pub enum GeminiDecisions {}

impl decisions::Api for GeminiDecisions {
    const NAME: &'static str = "Gemini";
    const MODEL: &'static str = "gemini-decision-2";
    const BASE: &'static str = DEVELOPER_API;

    fn authorization(key: &str) -> (HeaderName, String) {
        (HeaderName::from_static(KEY_HEADER), key.to_owned())
    }

    fn client(timeouts: Timeouts) -> Result<Client, Failure> {
        provider::client(timeouts)
    }

    fn questions(asked: &Questions) -> Result<Value, ClassifierError> {
        wire::questions(asked)
    }

    fn answers(
        response: Value,
        asked: &Questions,
        exit: Option<&Exit>,
    ) -> Result<Answers, ClassifierError> {
        if let Some(reason) = response
            .pointer("/prompt_feedback/block_reason")
            .filter(|v| !v.is_null())
        {
            let mut message = "the Decisions API blocked the input".to_owned();
            if let (Some(exit), Some(reason)) = (exit, reason.as_str()) {
                let detail =
                    Failure::said(vec![told(reason.to_owned(), MESSAGE_LIMIT)], false, None);
                message.push_str(": ");
                message.push_str(&exit.leave(&detail).message);
            }
            return Err(ClassifierError::new(message));
        }
        wire::answers(response, asked)
    }
}

#[cfg(test)]
mod tests;
