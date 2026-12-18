//! Unit tests for cleaning rules, ordering, profiles, and user-rule validation.

use std::collections::HashSet;

use super::defaults::DEFAULT_RULES;
use super::engine::CLEANUP_BOUNDARY_RULE_NAME;
use super::passes::capitalize_sentence_starts;
use super::*;

mod calendar_numbers;
mod numeric_contexts;
mod numeric_suffixes;
mod phrase_breaks;
mod question_carry;
mod sentence_ends;
mod spoken_numbers;
mod stutters;
mod user_rules;

fn numeric_test<'a>(
    input: &'a str,
    threshold: f64,
    kinds: &[super::numbers::NumberKind],
) -> super::engine::TransformResult<'a> {
    let (text, counts) = super::numbers::normalize(input, threshold, kinds);
    super::engine::TransformResult {
        text,
        matches: counts.iter().map(|(_, count)| count).sum(),
    }
}

fn normalize_spoken_numbers(input: &str, threshold: f64) -> super::engine::TransformResult<'_> {
    numeric_test(input, threshold, &[super::numbers::NumberKind::Spoken])
}

fn build_cleaner_for_test(
    profile: CleaningProfile,
    drop_trailing_period: bool,
    disabled: &HashSet<String>,
    user_rules: &[UserRule],
) -> Cleaner {
    build_cleaner_for_test_with_threshold(profile, drop_trailing_period, None, disabled, user_rules)
}

fn cleaner_with_number_threshold(threshold: Option<f64>) -> Cleaner {
    build_cleaner_for_test_with_threshold(
        CleaningProfile::Safe,
        false,
        threshold,
        &HashSet::new(),
        &[],
    )
}

fn build_cleaner_for_test_with_threshold(
    profile: CleaningProfile,
    drop_trailing_period: bool,
    number_threshold: Option<f64>,
    disabled: &HashSet<String>,
    user_rules: &[UserRule],
) -> Cleaner {
    let mut disabled: Vec<String> = disabled.iter().cloned().collect();
    disabled.sort();
    build_enabled_cleaner(
        profile,
        drop_trailing_period,
        number_threshold,
        &[],
        &disabled,
        user_rules,
    )
    .expect("rules must compile")
}

fn cleaner_keep_period(profile: CleaningProfile) -> Cleaner {
    build_cleaner_for_test(profile, false, &HashSet::new(), &[])
}

fn cleaner_messaging_default(profile: CleaningProfile) -> Cleaner {
    build_cleaner_for_test(profile, true, &HashSet::new(), &[])
}

fn assert_clean_cases(profile: CleaningProfile, cases: &[(&str, &str)]) {
    let cleaner = cleaner_keep_period(profile);
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(input, expected)| {
            let actual = cleaner.clean_text(input);
            (actual != *expected)
                .then(|| format!("input {input:?}: expected {expected:?}, got {actual:?}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} case(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn user_rule(name: &str, pattern: &str, replacement: &str, position: RulePosition) -> UserRule {
    UserRule {
        name: name.to_string(),
        description: None,
        pattern: pattern.to_string(),
        replacement: replacement.to_string(),
        position,
    }
}

#[test]
fn safe_profile_preserves_semantic_discourse_markers() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("So, I think this works.", "So, I think this works."),
            ("You know the rules.", "You know the rules."),
            ("You know what I mean?", "You know what I mean?"),
            ("It's like pulling teeth.", "It's like pulling teeth."),
            (
                "It is like 50 percent more expensive.",
                "It is like 50 percent more expensive.",
            ),
            (
                "Files, like Microsoft Word files.",
                "Files, like Microsoft Word files.",
            ),
        ],
    );
}

#[test]
fn aggressive_profile_retains_opt_in_stylistic_cleanup() {
    assert_clean_cases(
        CleaningProfile::Aggressive,
        &[
            ("So, I think this works.", "I think this works."),
            // Comma-less lead "So" is handled by a different rule
            // (`lead-discourse-word`, not `lead-discourse-comma`); keep both
            // covered.
            ("So I think this works.", "I think this works."),
            ("It's like, you know, hard.", "It's hard."),
            ("As in like tuple.", "As in tuple."),
            ("It is basically like broken.", "It is basically broken."),
            ("So, well, I mean, this works.", "This works."),
            ("You know what I mean, this works.", "This works."),
            ("So that works.", "That works."),
            ("Well the system works.", "The system works."),
            ("Like actually this works.", "Actually this works."),
            ("It is, I mean, difficult.", "It is difficult."),
            ("It is, I don't know, difficult.", "It is difficult."),
            ("Not like, I mean, impossible.", "Not impossible."),
            ("It is actually like broken.", "It is actually broken."),
            ("And actually like broken.", "And actually broken."),
        ],
    );
}

#[test]
fn you_know_requires_full_comma_delimiting() {
    assert_clean_cases(
        CleaningProfile::Aggressive,
        &[
            ("You know, this works.", "This works."),
            ("You know what I mean?", "You know what I mean?"),
            (
                "You know what the report says.",
                "You know what the report says.",
            ),
            ("It is, you know, difficult.", "It is difficult."),
        ],
    );
}

#[test]
fn filled_pauses_are_removed_before_acronyms_are_collapsed() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("I, um, think this works.", "I think this works."),
            ("uh, hello there.", "Hello there."),
            ("I, erm, agree.", "I agree."),
            ("Erm, I agree.", "I agree."),
            ("The ER team arrived.", "The ER team arrived."),
            ("I went to U M last year", "I went to UM last year"),
            ("our E R M framework", "Our ERM framework"),
            ("U H M", "UHM"),
        ],
    );
}

#[test]
fn standalone_filler_sentences_leave_no_orphaned_punctuation() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            (
                "I need to order groceries. Um. Then the furniture.",
                "I need to order groceries. Then the furniture.",
            ),
            (
                "I need to order groceries. Uh, um. Then the furniture.",
                "I need to order groceries. Then the furniture.",
            ),
            (
                "Okay. Um. Uh. Then the furniture.",
                "Okay. Then the furniture.",
            ),
            ("Okay. Um? Sure.", "Okay. Sure."),
            ("Um. Then the furniture.", "Then the furniture."),
            ("Is it done? Um.", "Is it done?"),
            ("That is great! Uh.", "That is great!"),
            ("Okay, um. Sure.", "Okay. Sure."),
            // Punctuation runs that no filler left behind stay intact,
            // whether or not the model spaced them.
            ("Wait... What?! Really?", "Wait... What?! Really?"),
            ("Really ? !", "Really?!"),
            ("Wait . . . what", "Wait... What"),
        ],
    );

    // A leftover terminator would otherwise shield the real final period from
    // messaging mode.
    let messaging = cleaner_messaging_default(CleaningProfile::Safe);
    assert_eq!(messaging.clean_text("Okay. Um."), "Okay");
}

#[test]
fn normal_profile_collapses_repeated_words() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("the the the cat", "The cat"),
            ("I I I think", "I think"),
            ("we i i think", "We I think"),
            ("we i I think", "We I think"),
            ("we we ran", "We ran"),
            ("did did happen", "Did happen"),
            ("has has changed", "Has changed"),
            ("I know that that is valid.", "I know that that is valid."),
            (
                "No no no, we are not doing that.",
                "No no no, we are not doing that.",
            ),
            ("Can can we split this?", "Can can we split this?"),
            ("We should be be better.", "We should be better."),
        ],
    );
}

#[test]
fn contracted_have_restarts_drop_the_false_start() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            (
                "I've I already have their updated script.",
                "I already have their updated script.",
            ),
            ("We've we have enough time.", "We have enough time."),
            ("You've already got it.", "You've already got it."),
        ],
    );
}

#[test]
fn aggressive_profile_can_collapse_ambiguous_repetitions() {
    assert_clean_cases(
        CleaningProfile::Aggressive,
        &[
            ("that that works", "That works"),
            ("no no no problem", "No problem"),
        ],
    );
}

#[test]
fn generic_prefix_stutter_rule_reports_all_matches_under_one_name() {
    let result = cleaner_keep_period(CleaningProfile::Safe)
        .try_clean("we sh sh should and d d definitely change")
        .unwrap();

    assert_eq!(result.text, "We should and definitely change");
    assert_eq!(
        result
            .rules_fired
            .iter()
            .find(|hit| hit.name == "repeated-prefix-stutter"),
        Some(&RuleHit {
            name: "repeated-prefix-stutter".to_string(),
            matches: 2,
        })
    );
}

#[test]
fn high_confidence_casual_forms_are_expanded() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("I'm gonna test it.", "I'm going to test it."),
            ("I'm gunna test it.", "I'm going to test it."),
            ("I've gotta leave.", "I've got to leave."),
            ("I wanna test it.", "I want to test it."),
            ("I wana test it.", "I want to test it."),
            ("It's kinda odd.", "It's kind of odd."),
            ("Gimme a second.", "Give me a second."),
            ("I left 'cause it was late.", "I left because it was late."),
        ],
    );
}

#[test]
fn complete_right_tag_questions_become_periods() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            (
                "The model can discover it, right?",
                "The model can discover it.",
            ),
            (
                "(In either case, it should be discoverable by the model, right?)",
                "(In either case, it should be discoverable by the model.)",
            ),
            ("Turn right?", "Turn right?"),
            ("Is that right?", "Is that right?"),
        ],
    );
}

#[test]
fn spaced_uppercase_letters_collapse_by_invariant() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("Use the O C R model.", "Use the OCR model."),
            ("This is an L L M code agent.", "This is an LLM code agent."),
            ("R L is a subset of S F T.", "RL is a subset of SFT."),
            ("Use the G G H C L I.", "Use the GGHCLI."),
            ("Let's A B test this.", "Let's AB test this."),
            (
                "A continue. B I also need this.",
                "A continue. BI also need this.",
            ),
            ("I I think this works.", "I think this works."),
        ],
    );
}

#[test]
fn identifier_formatting_uses_structural_rules_not_vocabulary_lists() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("RTX 50 90 release.", "RTX 50 90 release."),
            ("S M 1 20 support.", "SM 1 20 support."),
            ("Use F 32 and H 100.", "Use F32 and H100."),
            ("SM 120 is supported.", "SM120 is supported."),
            ("OK five minutes ago.", "OK 5 minutes ago."),
            ("US 30 remains open.", "US 30 remains open."),
            ("TV four is available.", "TV 4 is available."),
            ("About 3 50 K lines.", "About 3 50 K lines."),
            (
                "Use one twenty eight K context.",
                "Use one twenty eight K context.",
            ),
            ("Llama three seventy B.", "Llama three seventy B."),
            ("GPT two one twenty four M.", "GPT two one twenty four M."),
            ("OK five thirty.", "OK five thirty."),
            ("RTX fifty ninety.", "RTX fifty ninety."),
            ("SM one twenty.", "SM one twenty."),
            ("GPT 5 5 stays split.", "GPT 5 5 stays split."),
            ("I 5 stays separate.", "I 5 stays separate."),
            (
                "Email five@example.org about seven files.",
                "Email five@example.org about 7 files.",
            ),
            (
                "Visit FOUR.com or twenty.org.",
                "Visit FOUR.com or twenty.org.",
            ),
            (
                "Open https://four.example.com/five/six,seven and /tmp/five.txt.",
                "Open https://four.example.com/five/six,seven and /tmp/five.txt.",
            ),
            (
                "Delete five million.txt files.",
                "Delete 5 million.txt files.",
            ),
            ("Open Q 4.example.org.", "Open Q 4.example.org."),
            ("Read docs/five.txt,seven.", "Read docs/five.txt,seven."),
            (r"Save C:\five\four.txt.", r"Save C:\five\four.txt."),
        ],
    );
}

#[test]
fn capitalization_protects_decimals_versions_and_dotted_tokens() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("gpt 5.5 was tested.", "Gpt 5.5 was tested."),
            (
                "versions 3.5 and 3.6 already work.",
                "Versions 3.5 and 3.6 already work.",
            ),
            (
                "use dataset.filter and agents.md.",
                "Use dataset.filter and agents.md.",
            ),
            ("version 0.5.2 was released.", "Version 0.5.2 was released."),
            (
                "open claude.ai or gmail.com.",
                "Open claude.ai or gmail.com.",
            ),
            ("email test@gmail.com now.", "Email test@gmail.com now."),
            (
                "visit https://example.com?token=abc and https://example.com/a!b.",
                "Visit https://example.com?token=abc and https://example.com/a!b.",
            ),
            (
                "visit https://example.com? then continue.",
                "Visit https://example.com? Then continue.",
            ),
            (
                "i.e. this remains lowercase.",
                "i.e. this remains lowercase.",
            ),
            ("it worked. then it stopped.", "It worked. Then it stopped."),
            (
                "it worked! then it stopped? yes.",
                "It worked! Then it stopped? Yes.",
            ),
            // Sentence capitalization stops after a numeric sentence start.
            (
                "version. 2 changes are pending.",
                "Version. 2 changes are pending.",
            ),
            // Idempotent: already-capitalized sentences are left unchanged.
            (
                "Already capitalized. Still capitalized!",
                "Already capitalized. Still capitalized!",
            ),
            ("macOS works. eBay ships.", "macOS works. eBay ships."),
            ("iOS works. macOS continues.", "iOS works. macOS continues."),
        ],
    );
}

#[test]
fn capitalization_never_changes_letters_inside_technical_tokens() {
    use std::borrow::Cow;

    for input in [
        ".gitignore contains the config.",
        ".config/parakit.toml contains the config.",
        "__init__.py contains the module.",
        "Read config_.toml and __init__.py.",
        "/usr/bin/parakit starts the daemon.",
        "~/Projects/parakit contains the source.",
        "--config selects a file.",
        "#general is the default channel.",
        "Use foo!bar and foo?bar identifiers.",
        "Use foo!\"bar and foo?'bar identifiers.",
        "Visit https://example.com/.config and https://example.com/a!b.",
        "About gemini.google.com and config.toml.",
        "About Gemini.Google.com and config.Toml.",
    ] {
        let result = capitalize_sentence_starts(input);
        assert_eq!(result.text, input, "{input}");
        assert_eq!(result.matches, 0, "{input}");
        assert!(matches!(result.text, Cow::Borrowed(_)), "{input}");
    }
}

#[test]
fn capitalization_keeps_real_sentence_starts_after_separators_and_opening_quotes() {
    for profile in [CleaningProfile::Safe, CleaningProfile::Aggressive] {
        assert_clean_cases(
            profile,
            &[
                (
                    "Read config_.toml. then continue.",
                    "Read config_.toml. Then continue.",
                ),
                ("done! next? yes.", "Done! Next? Yes."),
                ("done!\nnext.", "Done!\nNext."),
                ("done. \"next\"", "Done. \"Next\""),
                ("done. (next)", "Done. (Next)"),
                ("done. [next]", "Done. [Next]"),
                ("done. “next”", "Done. “Next”"),
                ("done. 'next'", "Done. 'Next'"),
                ("¿cómo estás? ¡bien!", "¿Cómo estás? ¡Bien!"),
                ("done. *next*.", "Done. *Next*."),
                ("done. **next**.", "Done. **Next**."),
                ("-oh. yes.", "-Oh. Yes."),
                ("—oh. yes.", "—Oh. Yes."),
                (
                    "say config dot toml or config point toml.",
                    "Say config dot toml or config point toml.",
                ),
            ],
        );
    }
}

#[test]
fn trace_reports_ordered_rule_hits_and_counts() {
    let result = cleaner_keep_period(CleaningProfile::Safe)
        .try_clean("um, the the G P T model is gonna work.")
        .unwrap();
    assert_eq!(result.text, "The GPT model is going to work.");
    assert!(result.failure.is_none());
    // `filled-pauses`' match on "um," does not consume the space that
    // followed the comma in the input, so its single-space replacement
    // leaves a doubled space behind; `fix-collapse-spaces` cleans it up a
    // few rules later.
    assert_eq!(
        result.rules_fired,
        vec![
            RuleHit {
                name: "filled-pauses".to_string(),
                matches: 1,
            },
            RuleHit {
                name: "stutter-safe-words".to_string(),
                matches: 1,
            },
            RuleHit {
                name: "spaced-acronyms".to_string(),
                matches: 1,
            },
            RuleHit {
                name: "casual-gonna".to_string(),
                matches: 1,
            },
            RuleHit {
                name: "fix-collapse-spaces".to_string(),
                matches: 1,
            },
            RuleHit {
                name: "fix-trim".to_string(),
                matches: 1,
            },
            RuleHit {
                name: "capitalize-sentence-starts".to_string(),
                matches: 1,
            },
        ]
    );
}

#[test]
fn cleaner_is_idempotent() {
    let cleaner = cleaner_messaging_default(CleaningProfile::Safe);
    let once = cleaner.clean_text("um, the the G P T model is gonna work.");
    assert_eq!(cleaner.clean_text(&once), once);
}

#[test]
fn disabled_rules_are_removed_from_pipeline_and_ruleset() {
    let baseline = cleaner_keep_period(CleaningProfile::Safe);
    let disabled = HashSet::from(["filled-pauses".to_string()]);
    let without_filler = build_cleaner_for_test(CleaningProfile::Safe, false, &disabled, &[]);
    assert_eq!(
        without_filler.clean_text("hello, um, world"),
        "Hello, um, world"
    );
    assert_ne!(baseline.ruleset_id(), without_filler.ruleset_id());
}

#[test]
fn ruleset_id_is_stable_and_option_sensitive() {
    let first = cleaner_keep_period(CleaningProfile::Safe);
    let second = cleaner_keep_period(CleaningProfile::Safe);
    let aggressive = cleaner_keep_period(CleaningProfile::Aggressive);
    let messaging = cleaner_messaging_default(CleaningProfile::Safe);
    assert_eq!(first.ruleset_id(), second.ruleset_id());
    assert_ne!(first.ruleset_id(), aggressive.ruleset_id());
    assert_ne!(first.ruleset_id(), messaging.ruleset_id());

    let threshold = cleaner_with_number_threshold(Some(5.0));
    assert_ne!(first.ruleset_id(), threshold.ruleset_id());
}

#[test]
fn standard_user_rule_cleanup_boundary_exists_in_defaults() {
    assert!(
        DEFAULT_RULES
            .iter()
            .any(|rule| rule.name == CLEANUP_BOUNDARY_RULE_NAME),
        "{CLEANUP_BOUNDARY_RULE_NAME} must remain in DEFAULT_RULES"
    );
}

#[test]
fn numeric_rules_fingerprint_threshold_even_without_spoken_conversion() {
    let mut disabled = HashSet::from(["spoken-numbers".to_string()]);
    let defaults =
        build_cleaner_for_test_with_threshold(CleaningProfile::Safe, false, None, &disabled, &[]);
    let zero = build_cleaner_for_test_with_threshold(
        CleaningProfile::Safe,
        false,
        Some(0.0),
        &disabled,
        &[],
    );
    // The shared mixed-run guard still affects size compaction without
    // converting any spoken counts, so these policies must have distinct IDs.
    assert_eq!(defaults.clean_text("50 K or three"), "50 K or three");
    assert_eq!(zero.clean_text("50 K or three"), "50K or three");
    assert_ne!(defaults.ruleset_id(), zero.ruleset_id());

    disabled.extend(
        DEFAULT_RULES
            .iter()
            .filter(|rule| matches!(rule.kind, super::engine::RuleKind::Numbers(_)))
            .map(|rule| rule.name.to_string()),
    );
    let defaults =
        build_cleaner_for_test_with_threshold(CleaningProfile::Safe, false, None, &disabled, &[]);
    let zero = build_cleaner_for_test_with_threshold(
        CleaningProfile::Safe,
        false,
        Some(0.0),
        &disabled,
        &[],
    );
    assert_eq!(defaults.ruleset_id(), zero.ruleset_id());
}

#[test]
fn clean_result_remains_unchanged_when_no_pass_fires() {
    let result = cleaner_keep_period(CleaningProfile::Safe)
        .try_clean("Already clean.")
        .unwrap();
    assert_eq!(result.text, "Already clean.");
    assert!(result.rules_fired.is_empty());
    assert!(result.failure.is_none());
}

#[test]
fn procedural_noops_borrow_the_original_text() {
    use super::engine::TransformResult;
    use super::passes::*;
    use std::borrow::Cow;

    let transforms: [fn(&str) -> TransformResult<'_>; 4] = [
        normalize_apostrophe_cause,
        normalize_spaced_acronyms,
        drop_dangling_connective,
        capitalize_sentence_starts,
    ];
    let input = "Already clean. Café stays readable.";
    for transform in transforms {
        let result = transform(input);
        assert_eq!(result.matches, 0);
        assert!(matches!(result.text, Cow::Borrowed(text) if std::ptr::eq(text, input)));
    }
    assert!(matches!(
        normalize_spoken_numbers(input, DEFAULT_NUMBER_THRESHOLD).text,
        Cow::Borrowed(text) if std::ptr::eq(text, input)
    ));
}

#[test]
fn capitalization_retains_unicode_expansions_after_a_borrowed_prefix() {
    assert_eq!(
        capitalize_sentence_starts("Already clean. élan. ßeta. ǅungla.").text,
        "Already clean. Élan. SSeta. Ǆungla."
    );
}

#[test]
fn repeated_prefix_stutters_are_removed() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("we sh sh should go", "We should go"),
            ("we sh-sh-should go", "We should go"),
            ("we th th think so", "We think so"),
            ("we ch ch change it", "We change it"),
            ("we sh sh shutdown cleanly", "We shutdown cleanly"),
            ("it happened b b because", "It happened because"),
            ("it is d d definitely ready", "It is definitely ready"),
            ("we m m make it", "We make it"),
            ("we are s s sure", "We are sure"),
            // Repeat-count-2 cases: real boundary coverage of the rule's
            // `{1,3}` quantifier (a single-letter prefix repeated twice
            // before the matching word, not just once).
            ("t t t think", "Think"),
            ("I w w w want this", "I want this"),
            ("s s s sure", "Sure"),
        ],
    );
}

#[test]
fn cause_becomes_because() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            ("'cause it was late", "Because it was late"),
            ("that's'cause it works", "That's because it works"),
            ("I left 'cause it was late", "I left because it was late"),
            (
                "Café closed ’cause it was late",
                "Café closed because it was late",
            ),
            ("café’cause it works", "Café because it works"),
        ],
    );

    let disabled = HashSet::from(["fix-collapse-spaces".to_string(), "fix-trim".to_string()]);
    let without_whitespace_cleanup =
        build_cleaner_for_test(CleaningProfile::Safe, false, &disabled, &[]);
    assert_eq!(
        without_whitespace_cleanup.clean_text("I left 'cause it was late."),
        "I left because it was late."
    );
}

#[test]
fn whitespace_cleanup() {
    let cleaner = cleaner_messaging_default(CleaningProfile::Safe);
    assert_eq!(
        cleaner.clean_text("hello   world ,  foo ."),
        "Hello world, foo"
    );
}

#[test]
fn sentence_starts_are_capitalized_after_cleaning() {
    // Uses leading "So," stripping, which is Aggressive-gated in the merged
    // engine.
    let cleaner = cleaner_keep_period(CleaningProfile::Aggressive);
    assert_eq!(
        cleaner.clean_text("So, the cat ran. then it slept. \"then it woke.\""),
        "The cat ran. Then it slept. \"Then it woke.\""
    );
}

#[test]
fn capitalization_handles_leading_whitespace() {
    assert_eq!(
        capitalize_sentence_starts("   hello there").text,
        "   Hello there"
    );
}

#[test]
fn assert_rule_name_exists_works() {
    assert!(assert_rule_name_exists("filled-pauses", &[]).is_ok());
    assert!(assert_rule_name_exists("does-not-exist", &[]).is_err());
    let rules = vec![user_rule(
        "custom-hello",
        r"(?i)hello",
        "HI",
        RulePosition::Standard,
    )];
    assert!(assert_rule_name_exists("custom-hello", &rules).is_ok());
}

#[test]
fn rendered_rule_list_reports_enabled_state_for_user_rules() {
    let rules = vec![
        UserRule {
            description: Some("enabled description".to_string()),
            ..user_rule("custom-enabled", r"(?i)hello", "HI", RulePosition::Standard)
        },
        UserRule {
            description: Some("disabled description".to_string()),
            ..user_rule(
                "custom-disabled",
                r"(?i)goodbye",
                "BYE",
                RulePosition::Standard,
            )
        },
    ];
    let disabled = HashSet::from(["custom-disabled"]);

    let rendered = render_rule_list(CleaningProfile::Safe, true, &disabled, &rules);

    assert!(rendered.contains("name                              enabled  description (user)"));
    assert!(rendered.contains("custom-enabled                    yes      enabled description"));
    assert!(rendered.contains("custom-disabled                   no       disabled description"));
}

#[test]
fn final_period_removal_is_off_by_default_and_can_be_enabled() {
    let kept = cleaner_keep_period(CleaningProfile::Safe);
    assert_eq!(kept.clean_text("Keep this period."), "Keep this period.");
    assert!(!kept.drops_trailing_period());

    let dropped = cleaner_messaging_default(CleaningProfile::Safe);
    assert_eq!(dropped.clean_text("Drop this period."), "Drop this period");
    assert!(dropped.drops_trailing_period());
}

#[test]
fn final_period_removal_keeps_other_terminal_punctuation() {
    let messaging = cleaner_messaging_default(CleaningProfile::Safe);
    for (input, expected) in [
        ("Is it done?", "Is it done?"),
        ("That is great!", "That is great!"),
        ("Really?!", "Really?!"),
        ("Was it rewritten, etc.?", "Was it rewritten, etc.?"),
        ("Hmm...", "Hmm..."),
        (".", ""),
    ] {
        assert_eq!(messaging.clean_text(input), expected, "{input:?}");
    }
}

#[test]
fn dangling_connective_matrix() {
    assert_clean_cases(
        CleaningProfile::Safe,
        &[
            // Dropped after a period.
            ("The build is green. But", "The build is green."),
            ("I pushed the fix. So", "I pushed the fix."),
            // A trailing comma is promoted to a period.
            ("It works, but", "It works."),
            // Each application strips one trailing connective; applying that
            // repeatedly resolves a whole chain, so "And so." fully reduces
            // down to the real sentence underneath.
            ("It works. And so.", "It works."),
            // A real sentence ending in a word that is not on the
            // connective list is left alone.
            ("It works well.", "It works well."),
            // "and" mid-sentence, not at the very end, is never touched.
            (
                "The cat sat on the mat and the dog ran",
                "The cat sat on the mat and the dog ran",
            ),
            // A lone dangling connective with no preceding content is left
            // alone.
            ("So", "So"),
        ],
    );
}

#[test]
fn dangling_connective_removal_interacts_with_trailing_period_removal() {
    // The rule always leaves the sentence-final period behind; whether that
    // period itself survives depends only on the independent, default-on
    // `fix-trailing-period` messaging rule, exercised here both off and on.
    let kept = cleaner_keep_period(CleaningProfile::Safe);
    assert_eq!(
        kept.clean_text("The build is green. But"),
        "The build is green."
    );

    let messaging = cleaner_messaging_default(CleaningProfile::Safe);
    assert_eq!(
        messaging.clean_text("The build is green. But"),
        "The build is green"
    );
}

#[test]
fn dangling_connective_rule_can_be_disabled_by_name() {
    let disabled = HashSet::from(["drop-dangling-connective".to_string()]);
    let cleaner = build_cleaner_for_test(CleaningProfile::Safe, false, &disabled, &[]);
    assert_eq!(
        cleaner.clean_text("The build is green. But"),
        "The build is green. But"
    );
}

#[test]
fn fancy_regex_failure_fails_open_to_the_original_transcript() {
    // A backtrack limit of zero fails on the very first backtrack step
    // (`fancy_regex::vm` errors as soon as `backtrack_count > limit`), so
    // any input requiring more than a single deterministic pass through the
    // `repeated-prefix-stutter` pattern's unanchored search must error.
    let cleaner =
        Cleaner::new_with_backtrack_limit(CleaningProfile::Safe, false, &HashSet::new(), &[], 0)
            .expect("rule patterns must still compile with a zero backtrack limit");

    let input = "we sh sh should and d d definitely change";
    let try_clean_err = cleaner
        .try_clean(input)
        .expect_err("a backtrack limit of 0 must exhaust during matching");
    assert!(!try_clean_err.to_string().is_empty());

    // ...while `clean` must never propagate or panic: it fails open to the
    // exact original transcript and records the failure.
    let result = cleaner.clean(input);
    assert_eq!(result.text, input);
    assert!(result.rules_fired.is_empty());
    assert!(result.failure.is_some());
}
