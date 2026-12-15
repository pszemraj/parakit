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
        ("auto", TranscriptMode::Clean, ""),
        (" AUTO ", TranscriptMode::Verbatim, ""),
        (" FR ", TranscriptMode::Verbatim, "fr"),
        ("French", TranscriptMode::Clean, "fr"),
        ("ru", TranscriptMode::Clean, ""),
    ] {
        let session = FakeOptionSession::default();
        let options = InferenceOptions {
            language: language.parse().unwrap(),
            cohere_transcript_mode: mode,
            ..Default::default()
        };
        let family = Some(BackendFamily::CohereV2);
        configure_inference(&session, family, &options).unwrap();
        let controls = options.controls_for(family);
        assert_eq!(
            controls.cohere_language.as_deref(),
            Some(if expected_language.is_empty() {
                "auto"
            } else {
                expected_language
            })
        );
        assert_eq!(
            controls.cohere_transcript_mode.as_deref(),
            Some(mode.as_str())
        );
        assert!(controls.qwen_language.is_none());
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
    let options = user_qwen_options();
    let session = FakeOptionSession::default();
    configure_inference(&session, Some(BackendFamily::Qwen3), &options).unwrap();
    assert_eq!(*session.log.borrow(), ["language:English", "budget:1"]);
    let controls = options.controls_for(Some(BackendFamily::Qwen3));
    assert_eq!(controls.qwen_language.as_deref(), Some("English"));
    assert_eq!(controls.qwen_max_new_tokens, Some(1));
    assert!(controls.cohere_language.is_none());
    for family in [Some(BackendFamily::Parakeet), None] {
        let session = FakeOptionSession::default();
        configure_inference(&session, family, &options).unwrap();
        assert!(session.log.borrow().is_empty());
        assert_eq!(options.controls_for(family), InferenceControls::default());
    }
}

#[test]
fn token_budget_bounds() {
    assert_eq!(InferenceOptions::default().qwen_max_new_tokens, 512);
    for budget in [0, 1, 512, 4096, 4097, usize::MAX] {
        let options = InferenceOptions {
            qwen_max_new_tokens: budget,
            ..Default::default()
        };
        assert_eq!(options.validate().is_ok(), (1..=4096).contains(&budget));
    }
}

fn user_qwen_options() -> InferenceOptions {
    InferenceOptions {
        language: "en".parse().unwrap(),
        qwen_max_new_tokens: 1,
        ..Default::default()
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
