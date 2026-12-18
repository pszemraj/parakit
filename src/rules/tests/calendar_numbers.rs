//! Century pairs form years without calendar or product context cues.

use super::*;

#[test]
fn century_pairs_form_years_without_context_or_threshold_bypasses() {
    for profile in [CleaningProfile::Safe, CleaningProfile::Aggressive] {
        for threshold in [0.0, 4.0, 10.0] {
            let cleaner = build_cleaner_for_test_with_threshold(
                profile,
                false,
                Some(threshold),
                &HashSet::new(),
                &[],
            );
            for (input, expected) in [
                ("Twenty twenty six.", "2026."),
                ("Record twenty twenty six.", "Record 2026."),
                ("Nineteen ninety-nine.", "1999."),
                ("Eighteen seventy six.", "Eighteen seventy six."),
                ("Nineteen oh five.", "1905."),
                ("Twenty o six.", "2006."),
                ("Nineteen nought five.", "1905."),
                ("Twenty nought six.", "2006."),
                ("Twenty oh zero.", "2000."),
                ("Use 20 twenty six.", "Use 2026."),
                ("Use twenty 26.", "Use 2026."),
                ("Use 20 26.", "Use 20 26."),
                ("Use 19 oh 5.", "Use 1905."),
                ("Use 18 76.", "Use 18 76."),
                (
                    "In twenty twenty five and twenty twenty.",
                    "In 2025 and 2020.",
                ),
                (
                    "From nineteen thirty until twenty fifteen.",
                    "From 1930 until 2015.",
                ),
                ("Use twenty twenty six files.", "Use 2026 files."),
                ("In twenty twenty six in May.", "In 2026 in May."),
                (
                    "Born in nineteen ninety one in Ohio.",
                    "Born in 1991 in Ohio.",
                ),
                (
                    "In twenty twenty six a new era began.",
                    "In 2026 a new era began.",
                ),
                ("In twenty twenty six am I ready?", "In 2026 am I ready?"),
                (
                    "In twenty twenty six /work/five/files.",
                    "In 2026 /work/five/files.",
                ),
                ("In twenty twenty six us too.", "In 2026 us too."),
                ("May twenty sixth twenty twenty six.", "May 26th 2026."),
                (
                    "Q four twenty twenty five.",
                    if threshold <= 4.0 {
                        "Q4 2025."
                    } else {
                        "Q four 2025."
                    },
                ),
                ("Q4 twenty twenty five.", "Q4 2025."),
                ("Twenty uh twenty layers.", "2020 layers."),
                (
                    "The year seventeen seventy-six.",
                    "The year seventeen seventy-six.",
                ),
                (
                    "Columbus sailed in fourteen ninety two.",
                    "Columbus sailed in fourteen ninety two.",
                ),
                ("In thirteen oh five.", "In thirteen oh five."),
                ("In fifteen sixty four.", "In fifteen sixty four."),
                ("In sixteen sixty six.", "In sixteen sixty six."),
                ("At nineteen thirty.", "At 1930."),
                ("Use 14 92.", "Use 14 92."),
                ("Use twelve ninety two.", "Use twelve ninety two."),
                ("The year 19 06.", "The year 19 06."),
                ("The year 020 26.", "The year 020 26."),
                ("The year 20 026.", "The year 20 026."),
                ("In twenty\nthirty.", "In 20\n30."),
                (
                    "The year twenty point zero twenty six.",
                    "The year 20.0 26.",
                ),
            ] {
                assert_eq!(
                    cleaner.clean_text(input),
                    expected,
                    "{profile:?}/{threshold}: {input}"
                );
            }
        }
    }
}

#[test]
fn following_time_and_measurement_units_block_year_joining() {
    let cleaner = cleaner_keep_period(CleaningProfile::Safe);
    // Blocked year candidates use the same adjacent-run preservation as other
    // quantities, without clock cues or a separate clock grammar.
    for input in [
        "In twenty thirty minutes.",
        "Use twenty thirty weeks.",
        "Use twenty thirty months.",
        "Use twenty thirty years.",
        "Use twenty thirty meters.",
        "Use twenty thirty kilograms.",
        "Until nineteen thirty PM.",
        "Until nineteen thirty p.m.",
        "Until nineteen thirty AM.",
        "Until nineteen thirty AM/PM.",
        "Until nineteen thirty p.m./UTC.",
        "Use twenty twenty six GB.",
        "Use twenty twenty six GB/s.",
        "The speed was twenty twenty five km/h.",
        "The speed was twenty twenty five-km/h.",
        "Use twenty twenty five kW.h.",
        "Use twenty thirty ft.lbs.",
        "Use twenty twenty six MB.",
        "Use twenty twenty six Hz.",
        "Use twenty twenty six gigabytes.",
        "Use twenty twenty six percent.",
        "Use twenty thirty K.",
        "Use twenty thirty M.",
        "Use twenty thirty B.",
        "A twenty thirty-minute interval.",
        "At seven thirty.",
        "At 7 thirty pm.",
        "At seven 30 pm.",
        "I bought about five thirty-dollar gift cards.",
    ] {
        assert_eq!(cleaner.clean_text(input), input, "{input}");
    }
    for unit in "ms ns gb mb kb tb gib mib kib tib hz khz mhz ghz kg km cm mm fps rpm mph bpm mah kw mw gw px db"
        .split_whitespace()
    {
        for unit in [unit.to_string(), unit.to_uppercase()] {
            let input = format!("It took twenty thirty {unit}.");
            assert_eq!(cleaner.clean_text(&input), input);
        }
    }
    for noun in ["TV shows", "EV sales", "PS games", "A", "S", "V", "W", "G"] {
        let input = format!("In twenty twenty six {noun}.");
        assert_eq!(cleaner.clean_text(&input), format!("In 2026 {noun}."));
    }
    for (input, expected) in [
        ("We need twenty five-MB/s links.", "We need 25-MB/s links."),
        (
            "Set a one hundred twenty-km/h limit.",
            "Set a 120-km/h limit.",
        ),
        ("Open archive-five-MB/s.", "Open archive-five-MB/s."),
        ("In twenty twenty five ft.com grew.", "In 2025 ft.com grew."),
        // Abbreviations that double as names, honorifics, or initialisms are not units.
        (
            "In twenty nineteen Ma moved in with us.",
            "In 2019 Ma moved in with us.",
        ),
        ("Yes, twenty twenty ma'am.", "Yes, 2020 ma'am."),
        (
            "My twenty twenty four PB was three hours.",
            "My 2024 PB was three hours.",
        ),
        (
            "Her twenty twenty three MA thesis was good.",
            "Her 2023 MA thesis was good.",
        ),
        (
            "The twenty twenty KV cache paper.",
            "The 2020 KV cache paper.",
        ),
        (
            "The twenty twenty four MV came out.",
            "The 2024 MV came out.",
        ),
    ] {
        assert_eq!(cleaner.clean_text(input), expected, "{input}");
    }
}

#[test]
fn dates_and_identifier_words_follow_the_number_threshold() {
    for threshold in [0.0, 4.0, 10.0] {
        let cleaner = cleaner_with_number_threshold(Some(threshold));
        for (input, expected) in [
            ("Ship it on the twenty second.", "Ship it on the 22nd."),
            ("The twenty second century.", "The 22nd century."),
            ("The one hundred and second.", "The 102nd."),
            (
                "Ship it on twenty second, please.",
                "Ship it on 22nd, please.",
            ),
            (
                "Q two of twenty twenty six.",
                if threshold <= 2.0 {
                    "Q2 of 2026."
                } else {
                    "Q two of 2026."
                },
            ),
            ("Q five.", if threshold <= 5.0 { "Q5." } else { "Q five." }),
            (
                "I have eight B three hundred s.",
                if threshold <= 8.0 {
                    "I have 8 B300s."
                } else {
                    "I have eight B300s."
                },
            ),
            (
                "April first, twenty twenty four.",
                if threshold <= 1.0 {
                    "April 1st, 2024."
                } else {
                    "April first, 2024."
                },
            ),
            ("May twenty sixth.", "May 26th."),
            (
                "Use B two and SM one.",
                if threshold <= 1.0 {
                    "Use B2 and SM1."
                } else {
                    "Use B two and SM one."
                },
            ),
            (
                "Wait five o'clock.",
                if threshold <= 5.0 {
                    "Wait 5 o'clock."
                } else {
                    "Wait five o'clock."
                },
            ),
            (
                "Wait two o'clock.",
                if threshold <= 2.0 {
                    "Wait 2 o'clock."
                } else {
                    "Wait two o'clock."
                },
            ),
        ] {
            assert_eq!(cleaner.clean_text(input), expected, "{threshold}: {input}");
        }
    }
}

#[test]
fn calendar_and_identifier_renderers_have_independent_controls() {
    let disabled = HashSet::from(["spoken-numbers".to_string()]);
    let cleaner = build_cleaner_for_test(CleaningProfile::Safe, false, &disabled, &[]);
    assert_eq!(
        cleaner.clean_text("Q two of twenty twenty six."),
        "Q two of 2026."
    );
    assert_eq!(
        cleaner.clean_text("Q five of twenty twenty six."),
        "Q five of 2026."
    );
    assert_eq!(
        cleaner.clean_text("Q 5 of twenty twenty six."),
        "Q5 of 2026."
    );
    assert_eq!(cleaner.clean_text("Use 8 B 300 s."), "Use 8 B300s.");
    assert_eq!(
        cleaner.clean_text("Use eight B three hundred s."),
        "Use eight B three hundred s."
    );
    assert_eq!(
        cleaner.clean_text("Use eight B three hundreds."),
        "Use eight B three hundreds."
    );

    let disabled = HashSet::from(["numeric-identifiers".to_string()]);
    let cleaner = build_cleaner_for_test(CleaningProfile::Safe, false, &disabled, &[]);
    assert_eq!(
        cleaner.clean_text("Q five of twenty twenty six."),
        "Q 5 of 2026."
    );
    assert_eq!(
        cleaner.clean_text("Use eight B three hundred s."),
        "Use 8 B 300 s."
    );
    assert_eq!(
        cleaner.clean_text("Use eight B three hundreds."),
        "Use 8 B three hundreds."
    );

    let disabled = HashSet::from(["calendar-years".to_string()]);
    let cleaner = build_cleaner_for_test(CleaningProfile::Safe, false, &disabled, &[]);
    assert_eq!(
        cleaner.clean_text("Q five of twenty twenty six."),
        "Q5 of twenty twenty six."
    );
    assert_eq!(
        cleaner.clean_text("Q four twenty twenty five."),
        "Q four twenty twenty five."
    );
}
