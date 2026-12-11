//! Backend control dispatch and readiness option restoration regressions.

use super::*;
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct FakeOptionSession {
    language: RefCell<String>,
    budget: Cell<i32>,
    log: RefCell<Vec<String>>,
    reject_budget: Option<i32>,
}

impl InferenceOptionSession for FakeOptionSession {
    fn set_source_language(&self, language: &str) -> Result<(), String> {
        self.log.borrow_mut().push(format!("language:{language}"));
        *self.language.borrow_mut() = language.into();
        Ok(())
    }

    fn set_max_new_tokens(&self, budget: i32) -> Result<(), String> {
        self.log.borrow_mut().push(format!("budget:{budget}"));
        if self.reject_budget == Some(budget) {
            return Err("budget setter failed".into());
        }
        self.budget.set(budget);
        Ok(())
    }

    fn set_transcript_mode(&self, mode: &str) -> Result<(), String> {
        self.log.borrow_mut().push(format!("mode:{mode}"));
        Ok(())
    }

    fn set_word_timestamps(&self, enabled: bool) -> Result<(), String> {
        self.log.borrow_mut().push(format!("timestamps:{enabled}"));
        Ok(())
    }
}

#[test]
fn cohere_session_controls_disable_alignment_and_select_language_and_mode() {
    for (language, mode, expected_language) in [
        (None, crate::models::cohere::TranscriptMode::Clean, ""),
        (
            Some(" AUTO "),
            crate::models::cohere::TranscriptMode::Verbatim,
            "",
        ),
        (
            Some(" FR "),
            crate::models::cohere::TranscriptMode::Verbatim,
            "fr",
        ),
    ] {
        let session = FakeOptionSession::default();
        let options = InferenceOptions {
            cohere: CohereOptions {
                language: language.map(str::to_owned),
                transcript_mode: mode,
            },
            ..InferenceOptions::default()
        };
        options
            .validate_for_backend(Some(BackendFamily::CohereV2))
            .unwrap();
        configure_inference(&session, Some(BackendFamily::CohereV2), &options).unwrap();
        assert_eq!(
            *session.log.borrow(),
            [
                "timestamps:false".to_string(),
                format!("language:{expected_language}"),
                format!("mode:{}", mode.as_str())
            ]
        );
    }
}

#[test]
fn controls_are_dispatched_only_to_their_own_family() {
    let mut options = InferenceOptions::default();
    options.qwen.language = Some("unsupported".into());
    assert!(options
        .validate_for_backend(Some(BackendFamily::Qwen3))
        .is_err());
    assert!(options
        .validate_for_backend(Some(BackendFamily::CohereV2))
        .is_ok());
    let session = FakeOptionSession::default();
    configure_inference(&session, Some(BackendFamily::CohereV2), &options).unwrap();
    options.cohere.language = Some("ru".into());
    options.qwen = QwenOptions::default();
    assert!(options
        .validate_for_backend(Some(BackendFamily::CohereV2))
        .is_err());
    let session = FakeOptionSession::default();
    configure_inference(&session, Some(BackendFamily::Qwen3), &options).unwrap();
    assert_eq!(*session.log.borrow(), ["language:", "budget:512"]);
    for family in [Some(BackendFamily::Parakeet), None] {
        assert!(options.validate_for_backend(family).is_ok());
        let session = FakeOptionSession::default();
        configure_inference(&session, family, &options).unwrap();
        assert!(session.log.borrow().is_empty());
    }
}

fn user_qwen_options() -> QwenOptions {
    QwenOptions {
        language: Some("en".into()),
        max_new_tokens: 1,
    }
}

#[test]
fn readiness_restores_options_after_success_inference_error_and_setup_error() {
    for failure in ["none", "inference", "setup"] {
        let session = FakeOptionSession {
            reject_budget: (failure == "setup").then_some(512),
            ..FakeOptionSession::default()
        };
        let result = with_readiness_options(&session, &user_qwen_options(), || {
            assert_ne!(failure, "setup", "failed setup must not run inference");
            assert_eq!(*session.language.borrow(), "");
            assert_eq!(session.budget.get(), 512);
            if failure == "inference" {
                anyhow::bail!("readiness inference failed");
            }
            Ok(())
        });
        assert_eq!(result.is_err(), failure != "none", "{failure}");
        if let Err(error) = result {
            assert_eq!(
                error.to_string(),
                if failure == "setup" {
                    "budget setter failed"
                } else {
                    "readiness inference failed"
                }
            );
        }
        assert_eq!(*session.language.borrow(), "English", "{failure}");
        assert_eq!(session.budget.get(), 1, "{failure}");
        assert_eq!(
            *session.log.borrow(),
            ["language:", "budget:512", "language:English", "budget:1"]
        );
    }
}

#[test]
fn readiness_restoration_failure_is_reported() {
    let session = FakeOptionSession {
        reject_budget: Some(1),
        ..FakeOptionSession::default()
    };
    let error = with_readiness_options(&session, &user_qwen_options(), || Ok(())).unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("restore Qwen options after readiness"),
        "{message}"
    );
    assert!(message.contains("budget setter failed"), "{message}");
}

#[test]
fn panicking_readiness_still_restores_user_options() {
    let session = FakeOptionSession::default();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = with_readiness_options(&session, &user_qwen_options(), || panic!("native panic"));
    }));
    assert!(outcome.is_err());
    assert_eq!(*session.language.borrow(), "English");
    assert_eq!(session.budget.get(), 1);
}
