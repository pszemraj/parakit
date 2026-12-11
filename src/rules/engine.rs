//! Compiled cleaning engine.
//!
//! This module owns the rule/activation type system and the [`Cleaner`]
//! pipeline that compiles and applies rules in order, including its stable
//! [`ruleset_id`](Cleaner::ruleset_id) fingerprint. Built-in rule
//! definitions live in [`crate::rules::defaults`]; user-defined rules live
//! in [`crate::rules::user`]. This module compiles both into a single
//! ordered pipeline, splicing user rules at their configured position
//! relative to the built-in rule list.

use anyhow::{bail, Context, Result};
use fancy_regex::{Regex as FancyRegex, RegexBuilder as FancyRegexBuilder};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::panic::AssertUnwindSafe;

use super::defaults::DEFAULT_RULES;
use super::numbers::NumberKind;
#[cfg(test)]
use super::user::validate_user_rules;
use super::user::{compile_user_regex, RulePosition, UserRule};
use super::{CleanResult, CleaningProfile, RuleHit, CLEANER_VERSION, DEFAULT_NUMBER_THRESHOLD};

/// Backtrack step budget for every `fancy-regex` pass. Bounds worst-case
/// matching time for the small backreference-based subset of rules that use
/// the fancy-regex engine instead of the linear-time `regex` crate.
pub(crate) const FANCY_BACKTRACK_LIMIT: usize = 100_000;

/// Name of the first built-in rule in the final whitespace/punctuation
/// cleanup group. [`RulePosition::Standard`] user rules are spliced
/// immediately before this rule; [`RulePosition::First`] and
/// [`RulePosition::Last`] wrap the entire enabled built-in rule list
/// instead. The boundary is anchored to the canonical built-in order, so
/// disabling the boundary rule does not move `Standard` rules behind later
/// cleanup and capitalization passes.
pub(crate) const CLEANUP_BOUNDARY_RULE_NAME: &str = "fix-space-before-punct";

/// Built-in cleanup activation tier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Activation {
    /// Always active in both cleaning profiles.
    Safe,
    /// Active only under [`CleaningProfile::Aggressive`].
    Aggressive,
    /// Active only when the caller opts into trailing-period removal.
    DropTrailingPeriod,
}

impl Activation {
    /// Label shown in the `parakit rules list` tier column.
    ///
    /// # Returns
    ///
    /// `"safe"`, `"aggressive"`, or `"messaging-default"`.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Aggressive => "aggressive",
            Self::DropTrailingPeriod => "messaging-default",
        }
    }

    /// Whether a rule with this activation tier is active for the given
    /// profile and trailing-period setting.
    ///
    /// # Arguments
    ///
    /// * `profile` - Selected [`CleaningProfile`].
    /// * `drop_trailing_period` - Whether messaging-style terminal-period
    ///   removal is enabled.
    ///
    /// # Returns
    ///
    /// `true` for `Safe` unconditionally, for `Aggressive` only when
    /// `profile` is [`CleaningProfile::Aggressive`], and for
    /// `DropTrailingPeriod` only when `drop_trailing_period` is `true`.
    pub(crate) const fn enabled(
        self,
        profile: CleaningProfile,
        drop_trailing_period: bool,
    ) -> bool {
        match self {
            Self::Safe => true,
            Self::Aggressive => matches!(profile, CleaningProfile::Aggressive),
            Self::DropTrailingPeriod => drop_trailing_period,
        }
    }
}

/// Which engine compiles and applies a built-in rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EngineKind {
    Regex,
    FancyRegex,
    Procedural,
}

impl EngineKind {
    /// Label shown in the `parakit rules list` engine column.
    ///
    /// # Returns
    ///
    /// `"regex"`, `"fancy-regex"`, or `"procedural"`.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Regex => "regex",
            Self::FancyRegex => "fancy-regex",
            Self::Procedural => "procedural",
        }
    }
}

/// How a built-in [`Rule`] is compiled and applied: a linear-time `regex`
/// pattern, a bounded `fancy-regex` pattern, a procedural transform function,
/// or a configurable number category.
#[derive(Clone, Copy)]
pub(crate) enum RuleKind {
    Regex {
        pattern: &'static str,
        replacement: &'static str,
    },
    FancyRegex {
        pattern: &'static str,
        replacement: &'static str,
    },
    Procedural(fn(&str) -> TransformResult<'_>),
    Numbers(NumberKind),
    RepeatedWords,
}

impl RuleKind {
    /// # Returns
    ///
    /// The [`EngineKind`] that compiles and applies this rule.
    pub(crate) const fn engine(self) -> EngineKind {
        match self {
            Self::Regex { .. } => EngineKind::Regex,
            Self::FancyRegex { .. } => EngineKind::FancyRegex,
            Self::Procedural(_) | Self::Numbers(_) | Self::RepeatedWords => EngineKind::Procedural,
        }
    }
}

/// A single built-in cleaning rule definition.
#[derive(Clone, Copy)]
pub(crate) struct Rule {
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) activation: Activation,
    pub(crate) kind: RuleKind,
}

/// Output of one rule/pass application; no-op passes can borrow their input.
pub(crate) struct TransformResult<'a> {
    pub(crate) text: Cow<'a, str>,
    pub(crate) matches: usize,
}

#[derive(Debug)]
enum CompiledTransform {
    Regex {
        re: Regex,
        replacement: Cow<'static, str>,
    },
    FancyRegex {
        re: FancyRegex,
        replacement: &'static str,
    },
    Procedural(fn(&str) -> TransformResult<'_>),
    Numbers {
        kind: NumberKind,
        threshold: f64,
    },
    RepeatedWords {
        exceptions: Vec<Regex>,
    },
}

impl CompiledTransform {
    fn engine(&self) -> EngineKind {
        match self {
            Self::Regex { .. } => EngineKind::Regex,
            Self::FancyRegex { .. } => EngineKind::FancyRegex,
            Self::Procedural(_) | Self::Numbers { .. } | Self::RepeatedWords { .. } => {
                EngineKind::Procedural
            }
        }
    }

    /// Pattern/replacement text used to fingerprint this transform in
    /// [`compute_ruleset_id`]. `None` for procedural passes, which have no
    /// externally visible pattern text.
    fn identity(&self) -> Option<(&str, &str)> {
        match self {
            Self::Regex { re, replacement } => Some((re.as_str(), replacement.as_ref())),
            Self::FancyRegex { re, replacement } => Some((re.as_str(), replacement)),
            Self::Procedural(_) | Self::Numbers { .. } | Self::RepeatedWords { .. } => None,
        }
    }
}

#[derive(Debug)]
struct CompiledRule {
    name: String,
    /// `Some` only for spliced user rules; carries the configured position
    /// so [`compute_ruleset_id`] can distinguish two rule sets that differ
    /// only in where a same-named, same-patterned rule is spliced.
    position: Option<RulePosition>,
    transform: CompiledTransform,
}

/// Expand each match directly into the regex engine's output buffer.
struct CountedReplacement<'a> {
    replacement: &'a str,
    matches: &'a mut usize,
}

impl regex::Replacer for CountedReplacement<'_> {
    fn replace_append(&mut self, captures: &regex::Captures<'_>, output: &mut String) {
        *self.matches += 1;
        captures.expand(self.replacement, output);
    }
}

impl fancy_regex::Replacer for CountedReplacement<'_> {
    fn replace_append(&mut self, captures: &fancy_regex::Captures<'_>, output: &mut String) {
        *self.matches += 1;
        captures.expand(self.replacement, output);
    }
}

impl CompiledRule {
    fn apply<'a>(&self, input: &'a str) -> Result<TransformResult<'a>> {
        match &self.transform {
            CompiledTransform::Regex { re, replacement } => {
                let mut matches = 0;
                let text = re.replace_all(
                    input,
                    CountedReplacement {
                        replacement: replacement.as_ref(),
                        matches: &mut matches,
                    },
                );
                Ok(TransformResult { text, matches })
            }
            CompiledTransform::FancyRegex { re, replacement } => {
                let mut matches = 0;
                let text = re
                    .try_replacen(
                        input,
                        0,
                        CountedReplacement {
                            replacement,
                            matches: &mut matches,
                        },
                    )
                    .with_context(|| {
                        format!("rule '{}' failed during fancy-regex application", self.name)
                    })?;
                Ok(TransformResult { text, matches })
            }
            CompiledTransform::Procedural(transform) => Ok(transform(input)),
            CompiledTransform::Numbers { kind, threshold } => {
                let (text, hits) = super::numbers::normalize(input, *threshold, &[*kind]);
                Ok(TransformResult {
                    text,
                    matches: hits.iter().map(|(_, matches)| matches).sum(),
                })
            }
            CompiledTransform::RepeatedWords { exceptions } => {
                Ok(super::stutters::collapse_repeated_words(input, exceptions))
            }
        }
    }
}

/// Compiled transcript-cleaning pipeline.
///
/// Built by [`build_cleaner`](super::build_cleaner). Compiles the enabled
/// built-in rules plus any enabled user rules, spliced at their configured
/// [`RulePosition`], into a single ordered pipeline.
#[derive(Debug)]
pub struct Cleaner {
    rules: Vec<CompiledRule>,
    word_replacement_start: usize,
    profile: CleaningProfile,
    drop_trailing_period: bool,
    number_threshold: f64,
    ruleset_id: String,
}

impl Cleaner {
    /// Build a cleaner after rule metadata and numeric inputs have already
    /// been validated by the public rules facade.
    ///
    /// # Arguments
    ///
    /// * `profile` - Selected cleanup behavior tier.
    /// * `drop_trailing_period` - Whether terminal periods are removed.
    /// * `number_threshold` - Optional spoken cardinal/ordinal conversion threshold.
    /// * `repetition_exceptions` - Validated literal repeated-word exceptions.
    /// * `disabled` - Validated names excluded from the pipeline.
    /// * `user_rules` - Validated user-defined rules.
    ///
    /// # Returns
    ///
    /// A compiled cleaner.
    ///
    /// # Errors
    ///
    /// Returns an error if an enabled built-in or user regex cannot compile.
    pub(super) fn new_prevalidated(
        profile: CleaningProfile,
        drop_trailing_period: bool,
        number_threshold: Option<f64>,
        repetition_exceptions: &[String],
        disabled: &HashSet<String>,
        user_rules: &[UserRule],
    ) -> Result<Self> {
        Self::assemble(
            profile,
            drop_trailing_period,
            number_threshold,
            repetition_exceptions,
            disabled,
            user_rules,
            FANCY_BACKTRACK_LIMIT,
        )
    }

    /// Test-only constructor that accepts a deliberately tiny `fancy-regex`
    /// backtrack limit, so the fail-open path in [`Cleaner::clean`] can be
    /// exercised deterministically instead of relying on pathological input
    /// to exhaust the much larger production limit.
    ///
    /// # Arguments
    ///
    /// * `profile` - Selected [`CleaningProfile`].
    /// * `drop_trailing_period` - Enable the messaging-style terminal-period
    ///   removal rule.
    /// * `disabled` - Rule names to exclude, built-in or user-defined.
    /// * `user_rules` - User-defined rules to splice into the built-in list.
    /// * `backtrack_limit` - `fancy-regex` backtrack step budget to compile
    ///   with, in place of [`FANCY_BACKTRACK_LIMIT`].
    ///
    /// # Returns
    ///
    /// A compiled [`Cleaner`] ready to clean transcripts.
    ///
    /// # Errors
    ///
    /// Returns an error when a rule pattern cannot compile.
    #[cfg(test)]
    pub(crate) fn new_with_backtrack_limit(
        profile: CleaningProfile,
        drop_trailing_period: bool,
        disabled: &HashSet<String>,
        user_rules: &[UserRule],
        backtrack_limit: usize,
    ) -> Result<Self> {
        validate_user_rules(user_rules)?;
        Self::assemble(
            profile,
            drop_trailing_period,
            None,
            &[],
            disabled,
            user_rules,
            backtrack_limit,
        )
    }

    fn assemble(
        profile: CleaningProfile,
        drop_trailing_period: bool,
        number_threshold: Option<f64>,
        repetition_exceptions: &[String],
        disabled: &HashSet<String>,
        user_rules: &[UserRule],
        backtrack_limit: usize,
    ) -> Result<Self> {
        // `None` (the key left unset) resolves to `DEFAULT_NUMBER_THRESHOLD`.
        // An explicit `Some(0.0)` permits every eligible cardinal/ordinal and
        // has a different ruleset id than an unset threshold when spoken
        // conversion is enabled. Validation has already rejected negative
        // and non-finite values.
        let number_threshold = number_threshold.unwrap_or(DEFAULT_NUMBER_THRESHOLD);
        let mut enabled_defaults = Vec::with_capacity(DEFAULT_RULES.len());
        let mut cleanup_idx = None;
        for def in DEFAULT_RULES {
            if def.name == CLEANUP_BOUNDARY_RULE_NAME {
                cleanup_idx = Some(enabled_defaults.len());
            }
            if def.activation.enabled(profile, drop_trailing_period) && !disabled.contains(def.name)
            {
                enabled_defaults.push(def);
            }
        }
        let cleanup_idx = cleanup_idx.unwrap_or(enabled_defaults.len());

        let mut rules = Vec::with_capacity(enabled_defaults.len() + user_rules.len());
        push_user_rules(&mut rules, user_rules, RulePosition::First, disabled)?;
        for def in &enabled_defaults[..cleanup_idx] {
            rules.push(compile_default_rule(
                def,
                backtrack_limit,
                number_threshold,
                repetition_exceptions,
            )?);
        }
        push_user_rules(&mut rules, user_rules, RulePosition::Standard, disabled)?;
        for def in &enabled_defaults[cleanup_idx..] {
            rules.push(compile_default_rule(
                def,
                backtrack_limit,
                number_threshold,
                repetition_exceptions,
            )?);
        }
        push_user_rules(&mut rules, user_rules, RulePosition::Last, disabled)?;
        let word_replacement_start = rules.len();
        push_user_rules(
            &mut rules,
            user_rules,
            RulePosition::WordReplacement,
            disabled,
        )?;

        let ruleset_id = compute_ruleset_id(profile, drop_trailing_period, &rules);
        Ok(Self {
            rules,
            word_replacement_start,
            profile,
            drop_trailing_period,
            number_threshold,
            ruleset_id,
        })
    }

    /// Apply every enabled pass in order and retain rule-level attribution.
    ///
    /// # Returns
    ///
    /// A [`CleanResult`] with the cleaned `text`, the ordered `rules_fired`
    /// that changed the transcript, and `failure` always `None` (a failure
    /// aborts this method with `Err` instead of being recorded here).
    ///
    /// # Errors
    ///
    /// Returns an error if a bounded `fancy-regex` pass hits its runtime
    /// backtrack limit. Callers on a hot path (e.g. the daemon worker
    /// thread) should prefer [`Cleaner::clean`], which fails open to the
    /// original transcript instead of propagating this error.
    ///
    /// # Panics
    ///
    /// Passes are applied in their compiled order and do not panic on valid
    /// UTF-8; [`Cleaner::clean`] still catches a panic from a pass bug.
    pub fn try_clean(&self, input: &str) -> Result<CleanResult> {
        let mut text = Cow::Borrowed(input);
        let mut rules_fired = Vec::new();
        let (rules, word_replacements) = self.rules.split_at(self.word_replacement_start);

        let mut index = 0;
        while let Some(rule) = rules.get(index) {
            if let CompiledTransform::Numbers { threshold, .. } = &rule.transform {
                let mut enabled = Vec::new();
                while let Some(CompiledRule {
                    transform: CompiledTransform::Numbers { kind, .. },
                    ..
                }) = rules.get(index)
                {
                    enabled.push(*kind);
                    index += 1;
                }
                let (normalized, hits) =
                    super::numbers::normalize(text.as_ref(), *threshold, &enabled);
                if normalized.as_ref() != text.as_ref() {
                    for kind in enabled {
                        if let Some((_, matches)) = hits
                            .iter()
                            .find(|(candidate, matches)| *candidate == kind && *matches > 0)
                        {
                            rules_fired.push(RuleHit {
                                name: kind.name().to_string(),
                                matches: *matches,
                            });
                        }
                    }
                    text = Cow::Owned(normalized.into_owned());
                }
                continue;
            }
            index += 1;
            let transformed = rule.apply(text.as_ref())?;
            if transformed.matches == 0 || transformed.text.as_ref() == text.as_ref() {
                continue;
            }
            rules_fired.push(RuleHit {
                name: rule.name.clone(),
                matches: transformed.matches,
            });
            text = Cow::Owned(transformed.text.into_owned());
        }
        if let Some(replaced) =
            apply_word_replacements(word_replacements, text.as_ref(), &mut rules_fired)
        {
            text = Cow::Owned(replaced);
        }

        Ok(CleanResult {
            text: text.into_owned(),
            rules_fired,
            failure: None,
        })
    }

    /// Apply every enabled pass, failing open to the original transcript.
    ///
    /// If a bounded `fancy-regex` pass hits its runtime backtrack limit, or a
    /// pass panics, this returns the original `input` unchanged (never a
    /// partially-transformed string) with [`CleanResult::failure`] set to a
    /// description of the error or the panic message. This method never
    /// panics; it is the preferred entry point for production paths such as
    /// the daemon worker thread, where a panic would take down the worker.
    ///
    /// # Returns
    ///
    /// A [`CleanResult`]. On success it matches [`Cleaner::try_clean`]'s
    /// result. On a pass failure, `text` is the original `input`,
    /// `rules_fired` is empty, and `failure` holds the error description.
    ///
    /// # Errors
    ///
    /// This method is infallible: it returns `CleanResult`, not `Result`,
    /// and never propagates an `Err`. A cleaning-pass failure or panic is
    /// caught internally and surfaced through [`CleanResult::failure`]
    /// instead of as a `Result::Err`.
    #[must_use]
    pub fn clean(&self, input: &str) -> CleanResult {
        let failure = match std::panic::catch_unwind(AssertUnwindSafe(|| self.try_clean(input))) {
            Ok(Ok(result)) => return result,
            Ok(Err(err)) => format!("{err:#}"),
            Err(payload) => {
                let message = payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
                match message {
                    Some(message) => format!("cleaning pass panicked: {message}"),
                    None => "cleaning pass panicked".to_string(),
                }
            }
        };
        CleanResult {
            text: input.to_string(),
            rules_fired: Vec::new(),
            failure: Some(failure),
        }
    }

    /// Apply every enabled pass and return only the cleaned text.
    ///
    /// # Returns
    ///
    /// The `text` field of [`Cleaner::clean`]'s result.
    #[must_use]
    pub fn clean_text(&self, input: &str) -> String {
        self.clean(input).text
    }

    /// Number of enabled passes after profile, disable, and user-rule
    /// splicing.
    ///
    /// # Returns
    ///
    /// The number of compiled rules in the pipeline.
    #[must_use]
    pub fn active_rule_count(&self) -> usize {
        self.rules.len()
    }

    /// Selected cleanup profile.
    ///
    /// # Returns
    ///
    /// The [`CleaningProfile`] this cleaner was built with.
    #[must_use]
    pub const fn profile(&self) -> CleaningProfile {
        self.profile
    }

    /// Whether terminal-period deletion is enabled for messaging-style
    /// output.
    ///
    /// # Returns
    ///
    /// The `drop_trailing_period` flag this cleaner was built with.
    #[must_use]
    pub const fn drops_trailing_period(&self) -> bool {
        self.drop_trailing_period
    }

    /// Effective minimum spoken cardinal or ordinal converted to digits.
    ///
    /// # Returns
    ///
    /// [`DEFAULT_NUMBER_THRESHOLD`] when the configured threshold was
    /// unset, otherwise the configured value verbatim (including an
    /// explicit `0.0`, which permits every eligible cardinal and ordinal).
    #[must_use]
    pub const fn number_threshold(&self) -> f64 {
        self.number_threshold
    }

    /// Stable identifier derived from the ordered enabled pass set,
    /// including spliced user rules.
    ///
    /// # Returns
    ///
    /// The ruleset fingerprint computed by the private `compute_ruleset_id` at
    /// construction time.
    #[must_use]
    pub fn ruleset_id(&self) -> &str {
        &self.ruleset_id
    }
}

fn compile_default_rule(
    def: &'static Rule,
    backtrack_limit: usize,
    number_threshold: f64,
    repetition_exceptions: &[String],
) -> Result<CompiledRule> {
    let transform = match def.kind {
        RuleKind::Regex {
            pattern,
            replacement,
        } => CompiledTransform::Regex {
            re: Regex::new(pattern)
                .with_context(|| format!("rule '{}' has invalid regex", def.name))?,
            replacement: Cow::Borrowed(replacement),
        },
        RuleKind::FancyRegex {
            pattern,
            replacement,
        } => CompiledTransform::FancyRegex {
            re: {
                let mut builder = FancyRegexBuilder::new(pattern);
                builder.backtrack_limit(backtrack_limit);
                builder
                    .build()
                    .with_context(|| format!("rule '{}' has invalid fancy regex", def.name))?
            },
            replacement,
        },
        RuleKind::Procedural(transform) => CompiledTransform::Procedural(transform),
        RuleKind::Numbers(kind) => CompiledTransform::Numbers {
            kind,
            threshold: number_threshold,
        },
        RuleKind::RepeatedWords => CompiledTransform::RepeatedWords {
            exceptions: super::stutters::compile_repetition_exceptions(repetition_exceptions)?,
        },
    };
    Ok(CompiledRule {
        name: def.name.to_string(),
        position: None,
        transform,
    })
}

fn compile_user_rule(rule: &UserRule) -> Result<CompiledRule> {
    let re = compile_user_regex(rule)?;
    Ok(CompiledRule {
        name: rule.name.clone(),
        position: Some(rule.position),
        transform: CompiledTransform::Regex {
            re,
            replacement: Cow::Owned(rule.replacement.clone()),
        },
    })
}

/// Compile and append enabled `user_rules` entries at `position` to `rules`,
/// skipping names present in `disabled`. Every pattern has already passed
/// load-time validation before this filter runs.
///
/// # Errors
///
/// Returns an error naming the rule when its pattern is an invalid regex.
fn push_user_rules(
    rules: &mut Vec<CompiledRule>,
    user_rules: &[UserRule],
    position: RulePosition,
    disabled: &HashSet<String>,
) -> Result<()> {
    for rule in user_rules.iter().filter(|rule| rule.position == position) {
        if disabled.contains(&rule.name) {
            continue;
        }
        rules.push(compile_user_rule(rule)?);
    }
    Ok(())
}

fn apply_word_replacements(
    rules: &[CompiledRule],
    input: &str,
    rules_fired: &mut Vec<RuleHit>,
) -> Option<String> {
    let mut replacements = BTreeMap::new();
    for (index, rule) in rules.iter().enumerate() {
        let CompiledTransform::Regex { re, replacement } = &rule.transform else {
            unreachable!("word replacements compile to regex rules");
        };
        for matched in re.find_iter(input) {
            // Whole-word matches can share a range when two keys case-fold
            // to the same word. Keep the first enabled entry in key order.
            replacements.entry(matched.start()).or_insert((
                matched.end(),
                index,
                replacement.as_ref(),
            ));
        }
    }
    if replacements.is_empty() {
        return None;
    }

    let mut hits = vec![(0, false); rules.len()];
    let mut previous_end = 0;
    let edits = replacements
        .into_iter()
        .filter_map(|(start, (end, index, replacement))| {
            if start < previous_end {
                return None;
            }
            previous_end = end;

            let (matches, changed) = &mut hits[index];
            *matches += 1;
            *changed |= &input[start..end] != replacement;
            Some((start, end, replacement))
        });
    let output = super::passes::apply_replacements(input, edits).text;
    for (rule, (matches, changed)) in rules.iter().zip(hits) {
        if changed {
            rules_fired.push(RuleHit {
                name: rule.name.clone(),
                matches,
            });
        }
    }
    Some(output.into_owned())
}

fn compute_ruleset_id(
    profile: CleaningProfile,
    drop_trailing_period: bool,
    rules: &[CompiledRule],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CLEANER_VERSION.to_le_bytes());
    hasher.update(profile.as_str().as_bytes());
    hasher.update([u8::from(drop_trailing_period)]);
    for rule in rules {
        hasher.update([0]);
        hasher.update(rule.name.as_bytes());
        hasher.update([0]);
        hasher.update(rule.transform.engine().label().as_bytes());
        if let Some((pattern, replacement)) = rule.transform.identity() {
            hasher.update([0]);
            hasher.update(pattern.as_bytes());
            hasher.update([0]);
            hasher.update(replacement.as_bytes());
        }
        if let CompiledTransform::Numbers { threshold, .. } = &rule.transform {
            // Numeric passes share threshold-sensitive mixed-run guards,
            // even when spoken-number conversion is disabled.
            hasher.update([0]);
            hasher.update(b"number-threshold");
            hasher.update(threshold.to_bits().to_le_bytes());
        }
        if let CompiledTransform::RepeatedWords { exceptions } = &rule.transform {
            for pattern in exceptions {
                hasher.update([0]);
                hasher.update(b"repetition-exception");
                hasher.update(pattern.as_str().as_bytes());
            }
        }
        if let Some(position) = rule.position {
            hasher.update([0]);
            hasher.update(position.as_str().as_bytes());
        }
    }

    let digest = hasher.finalize();
    let short_hash = crate::checksum::hex_digest(&digest[..8]);
    format!("v{CLEANER_VERSION}-{}-{short_hash}", profile.as_str())
}

/// Validate the optional spoken cardinal/ordinal conversion threshold.
///
/// # Arguments
///
/// * `threshold` - Minimum eligible spoken cardinal/ordinal value rendered as digits, or `None` to resolve to [`DEFAULT_NUMBER_THRESHOLD`].
///
/// # Returns
///
/// `Ok(())` when the threshold is absent, zero, or a finite positive value.
///
/// # Errors
///
/// Returns an error when the threshold is negative, NaN, or infinite.
pub(crate) fn validate_number_threshold(threshold: Option<f64>) -> Result<()> {
    if let Some(value) = threshold {
        if !value.is_finite() || value < 0.0 {
            bail!(
                "number threshold must be a finite value greater than or equal to 0 (got {value})"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod rule_application_tests {
    use super::*;

    #[test]
    fn numeric_group_reports_categories_in_metadata_order() {
        let cleaner = Cleaner::new_prevalidated(
            CleaningProfile::Safe,
            false,
            None,
            &[],
            &HashSet::new(),
            &[],
        )
        .unwrap();
        let result = cleaner
            .try_clean("Python three point one two point four, Q five, five records")
            .unwrap();

        assert_eq!(result.text, "Python 3.12.4, Q5, 5 records");
        assert_eq!(
            result.rules_fired,
            [
                RuleHit {
                    name: "spoken-numbers".to_string(),
                    matches: 1,
                },
                RuleHit {
                    name: "spoken-versions".to_string(),
                    matches: 1,
                },
                RuleHit {
                    name: "numeric-identifiers".to_string(),
                    matches: 1,
                },
            ]
        );
    }

    #[test]
    fn single_numeric_rule_borrows_no_op_and_counts_its_category() {
        let rule = CompiledRule {
            name: NumberKind::Spoken.name().to_string(),
            position: None,
            transform: CompiledTransform::Numbers {
                kind: NumberKind::Spoken,
                threshold: DEFAULT_NUMBER_THRESHOLD,
            },
        };
        let unchanged = rule.apply("plain words").unwrap();
        assert!(matches!(unchanged.text, Cow::Borrowed("plain words")));
        assert_eq!(unchanged.matches, 0);

        let changed = rule.apply("five records").unwrap();
        assert_eq!(changed.text, "5 records");
        assert_eq!(changed.matches, 1);
    }

    #[test]
    fn regex_rules_borrow_unmatched_input_and_count_replacements() {
        let rule = CompiledRule {
            name: "test".to_string(),
            position: None,
            transform: CompiledTransform::Regex {
                re: Regex::new("match-me").expect("test regex"),
                replacement: Cow::Borrowed("replacement"),
            },
        };

        let applied = rule.apply("unchanged input").expect("apply regex");

        assert_eq!(applied.matches, 0);
        assert!(matches!(applied.text, Cow::Borrowed("unchanged input")));

        let applied = rule
            .apply("match-me and match-me")
            .expect("apply matching regex");
        assert_eq!(applied.matches, 2);
        assert_eq!(applied.text, "replacement and replacement");
    }

    #[test]
    fn regex_expansion_preserves_capture_and_literal_dollar_semantics() {
        for transform in [
            CompiledTransform::Regex {
                re: Regex::new(r"(?P<letter>[a-z])").unwrap(),
                replacement: Cow::Borrowed("${letter}$$${missing}"),
            },
            CompiledTransform::FancyRegex {
                re: FancyRegex::new(r"(?P<letter>[a-z])\1").unwrap(),
                replacement: "${letter}$$${missing}",
            },
        ] {
            let is_fancy = matches!(transform, CompiledTransform::FancyRegex { .. });
            let rule = CompiledRule {
                name: "capture-expansion".to_string(),
                position: None,
                transform,
            };
            let unchanged = rule.apply("123").unwrap();
            assert!(matches!(unchanged.text, Cow::Borrowed("123")));
            let input = if is_fancy { "aa bb" } else { "a b" };
            let changed = rule.apply(input).unwrap();
            assert_eq!(changed.text, "a$ b$");
            assert_eq!(changed.matches, 2);
        }
    }

    fn panic_with_str(_: &str) -> TransformResult<'_> {
        panic!("static message")
    }

    fn panic_with_string(_: &str) -> TransformResult<'_> {
        panic!("{} message", "formatted")
    }

    fn panic_without_text(_: &str) -> TransformResult<'_> {
        std::panic::panic_any(7_u32)
    }

    #[test]
    fn clean_fails_open_when_a_pass_panics() {
        type Pass = for<'a> fn(&'a str) -> TransformResult<'a>;
        let cases: [(Pass, &str); 3] = [
            (panic_with_str, "cleaning pass panicked: static message"),
            (
                panic_with_string,
                "cleaning pass panicked: formatted message",
            ),
            (panic_without_text, "cleaning pass panicked"),
        ];
        for (transform, failure) in cases {
            let mut cleaner = Cleaner::new_prevalidated(
                CleaningProfile::Safe,
                false,
                None,
                &[],
                &HashSet::new(),
                &[],
            )
            .unwrap();
            cleaner.rules.insert(
                0,
                CompiledRule {
                    name: "panics".to_string(),
                    position: None,
                    transform: CompiledTransform::Procedural(transform),
                },
            );
            cleaner.word_replacement_start += 1;

            let result = cleaner.clean("so um the thing");
            assert_eq!(result.text, "so um the thing");
            assert!(result.rules_fired.is_empty());
            assert_eq!(result.failure.as_deref(), Some(failure));
        }
    }
}
