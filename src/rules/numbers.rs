//! Parse original numeric spans, classify them, then render without re-reading output.

use super::number_words::{horizontal_gap, is_compound_unit, number_word, scale, zero_alias};
use std::borrow::Cow;
use std::ops::Range;
use text2num::{find_numbers, Language, Token};

/// Independently configurable numeric renderers sharing one parsed transcript.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NumberKind {
    Spoken,
    Version,
    Year,
    Identifier,
    Size,
}
impl NumberKind {
    /// # Returns
    /// The configuration and reporting name for this numeric type.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Spoken => "spoken-numbers",
            Self::Version => "spoken-versions",
            Self::Year => "calendar-years",
            Self::Identifier => "numeric-identifiers",
            Self::Size => "size-suffixes",
        }
    }
}

/// A token and its byte boundaries in the original transcript.
#[derive(Debug)]
pub(super) struct NumberToken<'a> {
    pub(super) text: &'a str,
    pub(super) lowercase: String,
    pub(super) start: usize,
    pub(super) end: usize,
}
impl Token for &NumberToken<'_> {
    fn text(&self) -> Cow<'_, str> {
        self.text.into()
    }
    fn text_lowercase(&self) -> Cow<'_, str> {
        // text2num strips a trailing s even from nouns ("ones", "OSS").
        // Zero aliases belong only inside an explicitly recognized structure.
        if number_word(&self.lowercase) && !zero_alias(&self.lowercase)
            || self.text.parse::<f64>().is_ok()
        {
            self.lowercase.as_str().into()
        } else {
            "~".into()
        }
    }
}

/// One parsed value with start/end indexing the original token array.
#[derive(Clone, Debug)]
pub(super) struct NumberSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) text: String,
    pub(super) value: f64,
    pub(super) ordinal: bool,
    pub(super) literal: bool,
}

/// A typed rendering proposal whose range indexes original tokens.
#[derive(Debug)]
pub(super) struct Replacement {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) text: String,
    pub(super) kind: NumberKind,
}

fn tokenize(input: &str) -> Vec<NumberToken<'_>> {
    // Find opaque spans separately. Trying these alternatives at every ordinary
    // token would repeatedly scan the rest of a space-free transcript.
    // Dotted names need more than an initial on at least one side, leaving
    // decimals, versions and p.m. to the number parser.
    let opaque = regex_static!(
        concat!(
            r"[^\s,;/\\]*[/\\]\S*|",
            r"[^\s,;/\\]*(?:@|\.[A-Za-z]{2}|[A-Za-z]{2}\.[A-Za-z])[^\s,;/\\]*"
        ),
        "numeric path, URL, email and dotted name regex"
    );
    let plain = regex_static!(
        r"[A-Za-z]+|[0-9]+(?:\.[0-9]+)*|[^\t ]",
        "numeric token regex"
    );
    let mut tokens = Vec::new();
    let mut push = |start, end| {
        let text: &str = &input[start..end];
        tokens.push(NumberToken {
            text,
            lowercase: text.to_ascii_lowercase(),
            start,
            end,
        });
    };
    let mut cursor = 0;
    for mut span in opaque
        .find_iter(input)
        .map(|m| m.range())
        .chain(std::iter::once(input.len()..input.len()))
    {
        // In "twenty five-MB/s" only the unit belongs to the opaque span.
        // Require a numeric prefix so paths like "archive-five-MB/s" stay whole.
        if let Some((amount, unit)) = input[span.clone()].rsplit_once('-') {
            if is_compound_unit(unit)
                && amount
                    .trim_start_matches(['(', '[', '"'])
                    .split('-')
                    .all(|part| {
                        number_word(&part.to_ascii_lowercase()) || part.parse::<f64>().is_ok()
                    })
            {
                span.start += amount.len() + 1;
            }
        }
        for token in plain.find_iter(&input[cursor..span.start]) {
            push(cursor + token.start(), cursor + token.end());
        }
        if !span.is_empty() {
            push(span.start, span.end);
        }
        cursor = span.end;
    }
    tokens
}

/// Classify and render enabled numeric types without re-reading rendered text.
///
/// # Arguments
/// * `input` - Original transcript text.
/// * `threshold` - Minimum value rendered by the general spoken-number rule.
/// * `enabled` - Numeric categories enabled in the compiled cleaner.
///
/// # Returns
/// Rendered text and per-type counts, retaining text outside accepted spans.
///
/// # Panics
/// Panics only if the built-in token regex cannot compile.
pub(super) fn normalize<'a>(
    input: &'a str,
    threshold: f64,
    enabled: &[NumberKind],
) -> (Cow<'a, str>, Vec<(NumberKind, usize)>) {
    let tokens = tokenize(input);
    if tokens.is_empty() {
        return (Cow::Borrowed(input), Vec::new());
    }
    let language = Language::english();
    let (initial, mut protected) = parse_spans(&tokens, &language);
    protected.extend(super::number_guards::protected(
        input,
        &tokens,
        &initial,
        enabled.contains(&NumberKind::Version),
        &language,
    ));
    let (spans, ambiguous) = parsed_slice(&tokens, 0..tokens.len(), &protected, &language);
    let mut proposals = super::number_versions::classify(input, &tokens, &spans, &language);
    proposals.extend(super::number_labels::classify(input, &tokens, &spans));
    // Version boundaries split parser spans before quantities are classified.
    // This operates on original tokens, including a remaining scale coefficient.
    let versions: Vec<_> = proposals
        .iter()
        .filter(|p| p.kind == NumberKind::Version && enabled.contains(&p.kind))
        .collect();
    let mut quantities = if versions.is_empty() {
        spans.clone()
    } else {
        Vec::new()
    };
    let mut position = 0;
    for version in &versions {
        if position < version.start {
            let range = position..version.start;
            quantities.extend(parsed_slice(&tokens, range, &protected, &language).0);
        }
        position = version.end;
        if let Ok(value) = version.text.parse::<f64>() {
            let mut end = version.end;
            while tokens
                .get(end)
                .is_some_and(|token| scale(&token.lowercase).is_some())
            {
                end += 1;
            }
            quantities.push(NumberSpan {
                start: version.start,
                end: version.end,
                text: version.text.clone(),
                value,
                ordinal: false,
                literal: true,
            });
            position = end;
        }
    }
    if !versions.is_empty() && position < tokens.len() {
        let range = position..tokens.len();
        quantities.extend(parsed_slice(&tokens, range, &protected, &language).0);
    }
    protected.extend(ambiguous);
    quantities.retain(|span| {
        !protected
            .iter()
            .any(|r| r.start < span.end && span.start < r.end)
    });
    quantities.sort_by_key(|span| span.start);
    let mut mixed = super::number_quantities::classify(
        input,
        &tokens,
        &quantities,
        threshold,
        enabled,
        &mut proposals,
    );
    let in_version = |at: usize| {
        enabled.contains(&NumberKind::Version)
            && proposals
                .iter()
                .any(|p| p.kind == NumberKind::Version && p.start < at && at < p.end)
    };
    // Unknown zero aliases stay as a complete original run. Only an explicit
    // version or a recognized century pair may interpret the alias as zero;
    // an alias inside an enabled version is already zero ("2.05K").
    let unknown_alias = |at: usize| zero_alias(&tokens[at].lowercase) && !in_version(at);
    for (index, pair) in spans.windows(2).enumerate() {
        if pair[0].end >= pair[1].start || !(pair[0].end..pair[1].start).all(unknown_alias) {
            continue;
        }
        let mut first = index;
        let mut last = index + 1;
        while first > 0 && spans[first - 1].end == spans[first].start {
            first -= 1;
        }
        while last + 1 < spans.len() && spans[last].end == spans[last + 1].start {
            last += 1;
        }
        mixed.push(spans[first].start..spans[last].end);
    }
    // Include leading aliases too ("double oh seven", "oh oh seven").
    for (index, span) in spans.iter().enumerate() {
        let mut start = span.start;
        while start > 0 && unknown_alias(start - 1) && !identifier_stem(input, &tokens, start) {
            start -= 1;
        }
        if start < span.start {
            let mut last = index;
            while last + 1 < spans.len() && spans[last].end == spans[last + 1].start {
                last += 1;
            }
            mixed.push(start..spans[last].end);
        }
    }
    // Protect unsupported leading decimals, but not prose such as "at this
    // point ten GPUs". A decimal tail is digit-spelled or has a leading zero.
    for (at, token) in tokens.iter().enumerate() {
        if token.lowercase == "point"
            && !proposals
                .iter()
                .any(|p| p.kind == NumberKind::Version && p.start < at && at < p.end)
        {
            let mut end = at + 1;
            while end < tokens.len()
                && (number_word(&tokens[end].lowercase) || zero_alias(&tokens[end].lowercase))
            {
                end += 1;
            }
            let tail = &tokens[at + 1..end];
            let digit = |token: &NumberToken<'_>| {
                matches!(
                    token.lowercase.as_str(),
                    "zero"
                        | "one"
                        | "two"
                        | "three"
                        | "four"
                        | "five"
                        | "six"
                        | "seven"
                        | "eight"
                        | "nine"
                ) || zero_alias(&token.lowercase)
            };
            if tail
                .first()
                .is_some_and(|t| t.lowercase == "zero" || zero_alias(&t.lowercase))
                || tail.len() >= 2 && tail.iter().all(digit)
                || at > 0
                    && tokens[at - 1]
                        .lowercase
                        .strip_suffix('s')
                        .is_some_and(number_word)
            {
                protected.push(at..end);
            }
        }
        // Scientific notation is not a supported numeric structure. Keep the
        // entire expression readable instead of converting only its exponent.
        if token.lowercase == "e" && at > 0 {
            let exponent = at
                + 1
                + usize::from(tokens.get(at + 1).is_some_and(|t| {
                    matches!(t.lowercase.as_str(), "minus" | "negative" | "plus")
                }));
            if let (Some(base), Some(power)) = (
                spans.iter().find(|s| s.end == at),
                spans.iter().find(|s| s.start == exponent),
            ) {
                protected.push(base.start..power.end);
            }
        }
    }
    // Spoken decimal versions participate in the same identifier join as
    // literal decimals, while keeping their attribution to spoken-versions.
    let occupied: Vec<_> = proposals
        .iter()
        .filter(|p| enabled.contains(&p.kind))
        .map(|p| p.start..p.end)
        .collect();
    for proposal in &mut proposals {
        if enabled.contains(&NumberKind::Identifier)
            && proposal.kind == NumberKind::Version
            && !proposal.text.starts_with('v')
            && identifier_stem(input, &tokens, proposal.start)
            && !occupied
                .iter()
                .any(|range| range.end == proposal.start && range.contains(&(proposal.start - 1)))
            && !spans
                .iter()
                .any(|next| next.start == proposal.end && !next.ordinal)
        {
            proposal.start -= 1;
            proposal.text.insert_str(0, tokens[proposal.start].text);
        }
    }
    // Literal dotted versions need no f64 value to compact a prefix.
    for (at, token) in tokens.iter().enumerate().skip(1) {
        let stem = &tokens[at - 1];
        if token.text.contains('.')
            && super::number_versions::literal(token.text)
            && !spans
                .iter()
                .any(|next| next.start == at + 1 && !next.ordinal)
            && identifier_stem(input, &tokens, at)
        {
            proposals.push(Replacement {
                start: at - 1,
                end: at + 1,
                text: format!("{}{}", stem.text, token.text),
                kind: NumberKind::Identifier,
            });
        }
    }
    let priority = |kind| match kind {
        NumberKind::Size => 5,
        NumberKind::Version => 4,
        NumberKind::Year => 3,
        NumberKind::Identifier => 2,
        NumberKind::Spoken => 1,
    };
    proposals.sort_by_key(|p| {
        (
            std::cmp::Reverse(priority(p.kind)),
            p.start,
            std::cmp::Reverse(p.end),
        )
    });
    let mut accepted: Vec<Replacement> = Vec::new();
    for proposal in proposals {
        if !enabled.contains(&proposal.kind)
            || !matches!(proposal.kind, NumberKind::Version | NumberKind::Year)
                && mixed
                    .iter()
                    .any(|range| range.start < proposal.end && proposal.start < range.end)
            || protected
                .iter()
                .any(|r| r.start < proposal.end && proposal.start < r.end)
            || accepted
                .iter()
                .any(|p| p.start < proposal.end && proposal.start < p.end)
        {
            continue;
        }
        accepted.push(proposal);
    }
    accepted.sort_by_key(|p| p.start);
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;
    let mut counts: Vec<(NumberKind, usize)> = Vec::new();
    for proposal in accepted {
        let start = tokens[proposal.start].start;
        let end = tokens[proposal.end - 1].end;
        output.push_str(&input[cursor..start]);
        output.push_str(&proposal.text);
        cursor = end;
        if input[start..end] != proposal.text {
            if let Some((_, count)) = counts.iter_mut().find(|(kind, _)| *kind == proposal.kind) {
                *count += 1;
            } else {
                counts.push((proposal.kind, 1));
            }
        }
    }
    output.push_str(&input[cursor..]);
    (
        if output == input {
            Cow::Borrowed(input)
        } else {
            Cow::Owned(output)
        },
        counts,
    )
}

/// # Arguments
/// * `input` - Original transcript text.
/// * `tokens` - Original tokens and byte boundaries.
/// * `start` - Index of the numeric token after the possible stem.
///
/// # Returns
/// Whether a token has an uppercase identifier stem immediately before it.
///
/// # Panics
/// Panics if `start` or token boundaries do not index the supplied input.
pub(super) fn identifier_stem(input: &str, tokens: &[NumberToken<'_>], start: usize) -> bool {
    start > 0 && {
        let stem = &tokens[start - 1];
        (stem.text == "SM"
            || stem.text.len() == 1
                && stem.text.bytes().all(|byte| byte.is_ascii_uppercase())
                && !matches!(stem.text, "A" | "I"))
            && identifier_boundary(input, tokens, start)
    }
}

/// Check the boundaries shared by ordinary stems and counted plural identifiers.
///
/// # Arguments
/// * `input` - Original transcript text.
/// * `tokens` - Original tokens and byte boundaries.
/// * `start` - Index of the number after the possible stem.
///
/// # Returns
/// Whether the prefix can join the following number without consuming an
/// attached suffix of a preceding number, such as `5A` or `5H`.
///
/// # Panics
/// Panics if `start` is zero or the token boundaries do not index the input.
pub(super) fn identifier_boundary(input: &str, tokens: &[NumberToken<'_>], start: usize) -> bool {
    let stem = &tokens[start - 1];
    let attached_suffix = start >= 2
        && tokens[start - 2].end == stem.start
        && super::number_versions::literal(tokens[start - 2].text);
    !attached_suffix
        && stem.end <= tokens[start].start
        && horizontal_gap(input, stem.end, tokens[start].start)
}

/// Parse a token range in pieces between protected ranges, so a greedy span
/// cannot absorb a protected word ("thirty second" as 32nd) and an adjacent
/// independent quantity cannot join a fractional numerator.
fn parsed_slice(
    tokens: &[NumberToken<'_>],
    range: Range<usize>,
    protected: &[Range<usize>],
    language: &Language,
) -> (Vec<NumberSpan>, Vec<Range<usize>>) {
    let mut spans = Vec::new();
    let mut ambiguous = Vec::new();
    let mut start = range.start;
    for end in range.start..=range.end {
        if end == range.end || protected.iter().any(|r| r.contains(&end)) {
            if start < end {
                let (mut parsed, ranges) = parse_spans(&tokens[start..end], language);
                for span in &mut parsed {
                    span.start += start;
                    span.end += start;
                }
                spans.extend(parsed);
                ambiguous.extend(ranges.into_iter().map(|r| r.start + start..r.end + start));
            }
            start = end + 1;
        }
    }
    (spans, ambiguous)
}

fn parse_range(
    tokens: &[NumberToken<'_>],
    range: Range<usize>,
    language: &Language,
) -> Vec<NumberSpan> {
    let mut spans: Vec<_> = find_numbers(tokens[range.clone()].iter(), language, 0.0)
        .into_iter()
        .map(|n| NumberSpan {
            start: range.start + n.start,
            end: range.start + n.end,
            text: n.text,
            value: n.value,
            ordinal: n.is_ordinal,
            literal: false,
        })
        .collect();
    for (at, token) in tokens.iter().enumerate().take(range.end).skip(range.start) {
        if token.text.starts_with(|ch: char| ch.is_ascii_digit())
            && !spans.iter().any(|n| n.start <= at && at < n.end)
        {
            if let Ok(value) = token.text.parse::<f64>() {
                spans.push(NumberSpan {
                    start: at,
                    end: at + 1,
                    text: token.text.into(),
                    value,
                    ordinal: false,
                    literal: true,
                });
            }
        }
    }
    spans.sort_by_key(|span| span.start);
    spans
}

fn parse_spans(
    tokens: &[NumberToken<'_>],
    language: &Language,
) -> (Vec<NumberSpan>, Vec<Range<usize>>) {
    let mut boundaries = vec![0, tokens.len()];
    for (at, token) in tokens.iter().enumerate() {
        if matches!(token.text, "\n" | "\r") {
            boundaries.extend([at, at + 1]);
        }
    }
    // An equal scale after "and" starts a separate quantity. Establish
    // these boundaries before a greedy parse can absorb the next coefficient.
    for (at, pair) in tokens.windows(2).enumerate() {
        let Some(rank) = scale(&pair[0].lowercase) else {
            continue;
        };
        if pair[1].lowercase != "and" {
            continue;
        }
        let limit = tokens[at + 2..]
            .iter()
            .position(|token| !number_word(&token.lowercase) && token.text.parse::<f64>().is_err())
            .map_or(tokens.len(), |end| at + 2 + end);
        let following = &tokens[at + 2..limit];
        let Some(next) = find_numbers(following.iter(), language, 0.0)
            .into_iter()
            .next()
        else {
            continue;
        };
        if next.start != 0 {
            continue;
        }
        let lead = (1..next.end)
            .find(|&index| {
                following[index].lowercase == "and"
                    && scale(&following[index - 1].lowercase).is_none()
            })
            .unwrap_or(next.end);
        let decimal = following[..lead]
            .iter()
            .any(|token| token.lowercase == "point");
        let end = if decimal && lead == next.end {
            (lead + 1).min(following.len())
        } else {
            lead
        };
        if following[..end]
            .iter()
            .filter_map(|token| scale(&token.lowercase))
            .fold(0.0, f64::max)
            == rank
        {
            boundaries.push(at + 2);
        }
    }
    for _ in 0..4 {
        let mut protected = Vec::new();
        boundaries.sort_unstable();
        boundaries.dedup();
        let spans: Vec<_> = boundaries
            .windows(2)
            .flat_map(|w| parse_range(tokens, w[0]..w[1], language))
            .collect();
        let mut added = Vec::new();
        for span in &spans {
            for at in span.start + 1..span.end.saturating_sub(1) {
                if tokens[at].lowercase == "and" && scale(&tokens[at - 1].lowercase).is_none() {
                    added.push(at + 1);
                }
            }
        }
        for pair in spans.windows(2) {
            let (count, next) = (&pair[0], &pair[1]);
            if count.end + 1 == next.start && tokens[count.end].lowercase == "and" {
                let before = tokens[count.start..count.end]
                    .iter()
                    .filter_map(|t| scale(&t.lowercase))
                    .fold(0.0, f64::max);
                let after = tokens[next.start..next.end]
                    .iter()
                    .filter_map(|t| scale(&t.lowercase))
                    .fold(0.0, f64::max);
                if before > 0.0 && before == after {
                    added.push(next.start);
                }
            }
            if count.end != next.start
                || count.ordinal
                || next.ordinal
                || count.literal
                || scale(&tokens[next.start].lowercase).is_none()
            {
                continue;
            }
            if tokens[count.start..count.end]
                .iter()
                .any(|t| t.lowercase == "point")
            {
                continue;
            }
            if scale(&tokens[count.end - 1].lowercase).is_some()
                && tokens[count.start..count.end]
                    .iter()
                    .filter_map(|token| scale(&token.lowercase))
                    .fold(0.0, f64::max)
                    < scale(&tokens[next.start].lowercase).unwrap()
            {
                protected.push(count.start..next.end);
                continue;
            }
            let splits: Vec<_> = (count.start + 1..count.end)
                .filter(|&at| {
                    let head = at - usize::from(tokens[at - 1].lowercase == "and");
                    scale(&tokens[at].lowercase).is_none()
                        && !matches!(tokens[at].text, "-" | "and")
                        && tokens[at - 1].text != "-"
                        && one_cardinal(&tokens[count.start..head], language)
                        && one_cardinal(&tokens[at..next.end], language)
                })
                .collect();
            if let [at] = splits.as_slice() {
                added.push(*at);
            } else {
                protected.push(count.start..next.end);
            }
        }
        added.retain(|at| !boundaries.contains(at));
        if added.is_empty() {
            return (spans, protected);
        }
        boundaries.extend(added);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    (
        boundaries
            .windows(2)
            .flat_map(|w| parse_range(tokens, w[0]..w[1], language))
            .collect(),
        Vec::new(),
    )
}

fn one_cardinal(tokens: &[NumberToken<'_>], language: &Language) -> bool {
    matches!(find_numbers(tokens.iter(), language, 0.0).as_slice(), [number] if number.start == 0 && number.end == tokens.len() && !number.is_ordinal)
}
