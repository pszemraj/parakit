//! Keeps the shipped config documentation in step with the config schema.
//!
//! `docs/config_reference.toml` documents every key, `docs/example.toml` is the
//! starter config, and [`TEMPLATE`] is what `parakit config init` writes. The
//! set of accepted keys is derived from the deserializer itself: serde's
//! unknown-key error lists the names a table accepts. The comparisons fail in
//! both directions, so a key added to or removed from the schema cannot go
//! undocumented, and a documented key cannot outlive its removal.
//! Descriptions may live in shared section comments; tests enforce schema and
//! effective values rather than requiring repeated prose above each key.

use super::*;
use clap::ValueEnum;
use std::collections::{BTreeMap, BTreeSet};

const REFERENCE: &str = include_str!("../docs/config_reference.toml");
const EXAMPLE: &str = include_str!("../docs/example.toml");
const CONFIGURATION_GUIDE: &str = include_str!("../docs/configuration.md");

/// Key that no table accepts, used to make serde list the accepted names.
const PROBE_KEY: &str = "zz_probe";

/// Tables nested inside [`ConfigFile`], as dotted paths. A trailing `[]` marks
/// an array of tables. This is the only hand-written part of the schema walk;
/// [`accepted_key_paths`] fails when a listed table is not reachable, and a
/// table missing here surfaces as an undocumented leaf key.
const TABLES: &[&str] = &[
    "daemon",
    "qwen",
    "cohere",
    "cleaning",
    "logging",
    "hotkey",
    "rules",
    "rules.user[]",
];

/// Join a table path and a key name into a dotted key path.
fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}.{name}")
    }
}

/// Build a document whose only content is an unknown key inside `table`.
fn probe_document(table: &str) -> String {
    if table.is_empty() {
        return format!("{PROBE_KEY} = 1\n");
    }
    match table.strip_suffix("[]") {
        Some(array) => format!("[[{array}]]\n{PROBE_KEY} = 1\n"),
        None => format!("[{table}]\n{PROBE_KEY} = 1\n"),
    }
}

/// Return the key names `table` accepts, as listed by serde's unknown-key error.
fn accepted_names(table: &str) -> BTreeSet<String> {
    let error = toml::from_str::<ConfigFile>(&probe_document(table))
        .expect_err("an unknown key must be rejected");
    let message = error.message();
    assert!(
        message.contains(&format!("unknown field `{PROBE_KEY}`")),
        "table `{table}`: probe rejected for another reason: {message}"
    );
    let (_, listed) = message
        .split_once("expected ")
        .unwrap_or_else(|| panic!("table `{table}`: error lists no accepted keys: {message}"));
    listed
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// Return every scalar-or-list key path the program accepts, such as
/// `daemon.threads` or `rules.user[].pattern`.
fn accepted_key_paths() -> BTreeSet<String> {
    fn walk(table: &str, keys: &mut BTreeSet<String>, visited: &mut BTreeSet<String>) {
        visited.insert(table.to_owned());
        for name in accepted_names(table) {
            let path = join(table, &name);
            let nested = TABLES.iter().copied().find(|candidate| {
                *candidate == path || candidate.strip_suffix("[]") == Some(path.as_str())
            });
            match nested {
                Some(child) => walk(child, keys, visited),
                None => {
                    keys.insert(path);
                }
            }
        }
    }

    let mut keys = BTreeSet::new();
    let mut visited = BTreeSet::new();
    walk("", &mut keys, &mut visited);
    for table in TABLES {
        assert!(
            visited.contains(*table),
            "table `{table}` in TABLES is not accepted by the schema"
        );
    }
    keys
}

/// Whether `text` is a TOML key assignment with a plain snake_case key.
fn is_key_assignment(text: &str) -> bool {
    text.split_once(" = ").is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    })
}

/// Whether `text` is a whole-line TOML table or array-of-tables header.
fn is_table_header(text: &str) -> bool {
    !text.contains(' ')
        && ((text.starts_with("[[") && text.ends_with("]]"))
            || (text.starts_with('[') && text.ends_with(']') && !text.starts_with("[[")))
}

/// Return the dotted path a header opens, with `[]` marking an array of tables.
fn header_path(header: &str) -> String {
    match header.strip_prefix("[[") {
        Some(array) => format!("{}[]", array.trim_end_matches("]]")),
        None => header
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned(),
    }
}

/// Return `text` with every commented-out example key and table header
/// uncommented, so the examples can be parsed and loaded.
fn uncomment_examples(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match line.strip_prefix("# ") {
            Some(rest) if is_key_assignment(rest) || is_table_header(rest) => out.push_str(rest),
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Flatten parsed TOML into the key paths used by [`accepted_key_paths`].
fn flatten(value: &toml::Value, path: &str, keys: &mut BTreeSet<String>) {
    // Replacement words are user-chosen map keys, not fixed schema fields.
    if path == "replacements" {
        keys.insert(path.to_owned());
        return;
    }
    match value {
        toml::Value::Table(table) => {
            for (name, child) in table {
                flatten(child, &join(path, name), keys);
            }
        }
        toml::Value::Array(items)
            if !items.is_empty() && items.iter().all(toml::Value::is_table) =>
        {
            for item in items {
                flatten(item, &format!("{path}[]"), keys);
            }
        }
        _ => {
            keys.insert(path.to_owned());
        }
    }
}

/// Return the key paths a TOML text uses, counting commented-out example keys.
fn documented_key_paths(text: &str) -> BTreeSet<String> {
    set_key_paths(&uncomment_examples(text))
}

/// Return the key paths a TOML text sets without uncommenting anything.
fn set_key_paths(text: &str) -> BTreeSet<String> {
    let table: toml::Table = text.parse().expect("text must be valid TOML");
    let mut keys = BTreeSet::new();
    flatten(&toml::Value::Table(table), "", &mut keys);
    keys
}

/// One key of the reference and the comment lines directly above it.
struct KeyBlock {
    /// Comment lines above the key, without the leading `# `.
    comments: Vec<String>,
}

impl KeyBlock {
    fn first_line(&self) -> &str {
        self.comments.first().map_or("", String::as_str)
    }
}

/// Group the keys of a reference file with the comment block above each.
///
/// A blank line or a table header ends a comment block, so a section
/// introduction must be separated from the first key by a blank line.
fn key_blocks(text: &str) -> BTreeMap<String, KeyBlock> {
    let mut blocks = BTreeMap::new();
    let mut table = String::new();
    let mut comments: Vec<String> = Vec::new();
    for line in text.lines() {
        let body = match line.strip_prefix("# ") {
            Some(rest) if is_key_assignment(rest) || is_table_header(rest) => rest,
            _ => line,
        };
        if is_table_header(body) {
            table = header_path(body);
            comments.clear();
        } else if is_key_assignment(body) {
            let name = body.split_once(" = ").expect("checked above").0;
            let previous = blocks.insert(
                join(&table, name),
                KeyBlock {
                    comments: std::mem::take(&mut comments),
                },
            );
            assert!(
                previous.is_none(),
                "`{}` is documented twice",
                join(&table, name)
            );
        } else if let Some(comment) = line.strip_prefix('#') {
            comments.push(comment.trim_start().to_owned());
        } else {
            comments.clear();
        }
    }
    blocks
}

fn write_fixture(name: &str, contents: &str) -> PathBuf {
    crate::test_support::write_config_fixture("parakit-config-reference-test", name, contents)
}

#[test]
fn repetition_exceptions_validate_even_when_cleaning_is_disabled() {
    let path = write_fixture(
        "repetition-exceptions-valid",
        "[cleaning]\nenabled = false\nrepetition_exceptions = [\"Paddle\", \"chinny\\tchin chin\"]\n",
    );
    assert_eq!(
        load_from_path(&path)
            .unwrap()
            .cleaning
            .repetition_exceptions,
        ["Paddle", "chinny\tchin chin"]
    );
    for (slug, value) in [
        ("empty", r#"[""]"#),
        ("blank", r#"[" \t "]"#),
        ("regex", r#"["paddle.*"]"#),
        ("punctuation", r#"["chinny, chin chin"]"#),
        ("newline", r#"["chinny\nchin chin"]"#),
    ] {
        let path = write_fixture(
            &format!("repetition-exceptions-{slug}"),
            &format!("[cleaning]\nenabled = false\nrepetition_exceptions = {value}\n"),
        );
        let error = format!("{:#}", load_from_path(&path).unwrap_err());
        assert!(error.contains("repetition_exceptions"), "{error}");
        assert!(error.contains(&path.display().to_string()), "{error}");
    }
}

/// Render every effective value of the config, one entry per scalar key,
/// resolved the way the daemon resolves it with no CLI flags.
fn effective_snapshot(config: &ConfigFile) -> BTreeMap<&'static str, String> {
    let cleaner = parakit::rules::build_enabled_cleaner(
        config.cleaning.effective_profile(),
        !config.cleaning.keep_trailing_period(),
        config.cleaning.number_threshold,
        &config.cleaning.repetition_exceptions,
        &config.cleaning.merged_disabled_rules(&[]),
        &config
            .effective_user_rules()
            .expect("configured replacements must be valid"),
    )
    .expect("a loaded config builds a cleaner");

    let mut snapshot = BTreeMap::new();
    let mut put = |key: &'static str, value: String| {
        snapshot.insert(key, value);
    };
    put("daemon.model", format!("{:?}", config.daemon.model));
    put(
        "daemon.model_preset",
        format!("{:?}", config.daemon.model_preset),
    );
    put(
        "daemon.quantize",
        config
            .daemon
            .quantize
            .unwrap_or_default()
            .as_str()
            .to_owned(),
    );
    put(
        "qwen.language",
        format!("{:?}", config.qwen.options().normalized_language().unwrap()),
    );
    put(
        "qwen.max_new_tokens",
        config.qwen.options().max_new_tokens.to_string(),
    );
    put(
        "qwen.context_on_default_hotkey",
        config.qwen.context_on_default_hotkey().to_string(),
    );
    put(
        "qwen.context_dictations",
        config.qwen.context_dictations().to_string(),
    );
    put(
        "qwen.context_max_age_minutes",
        config.qwen.context_max_age_minutes().to_string(),
    );
    let cohere = config.cohere.options();
    put(
        "cohere.language",
        format!("{:?}", cohere.normalized_language().unwrap()),
    );
    put(
        "cohere.transcript_mode",
        cohere.transcript_mode.as_str().to_owned(),
    );
    put(
        "daemon.device",
        format!("{:?}", config.daemon.effective_device()),
    );
    put("daemon.threads", format!("{:?}", config.daemon.threads));
    put(
        "daemon.model_idle_minutes",
        config.daemon.effective_model_idle_minutes().to_string(),
    );
    put(
        "daemon.paste_mode",
        format!("{:?}", config.daemon.effective_paste_mode()),
    );
    #[cfg(target_os = "linux")]
    put(
        "daemon.insertion_backend",
        config
            .daemon
            .effective_insertion_backend()
            .label()
            .to_owned(),
    );
    #[cfg(not(target_os = "linux"))]
    put("daemon.insertion_backend", "ignored".to_owned());
    put(
        "daemon.keep_transcript_clipboard",
        config.daemon.keep_transcript_clipboard().to_string(),
    );
    put("daemon.sounds", config.daemon.sounds_enabled().to_string());
    put("daemon.verbose", config.daemon.verbose().to_string());
    put(
        "daemon.transcript_history",
        config.daemon.effective_transcript_history().to_string(),
    );
    let backend = config
        .daemon
        .model
        .is_none()
        .then(|| config.daemon.model_preset.unwrap_or_default().backend());
    put(
        "cleaning.enabled",
        config.cleaning.enabled_for(backend).to_string(),
    );
    put("cleaning.profile", cleaner.profile().to_string());
    put(
        "cleaning.keep_trailing_period",
        (!cleaner.drops_trailing_period()).to_string(),
    );
    put(
        "cleaning.number_threshold",
        cleaner.number_threshold().to_string(),
    );
    put(
        "cleaning.repetition_exceptions",
        format!("{:?}", config.cleaning.repetition_exceptions),
    );
    put(
        "cleaning.disabled_rules",
        format!("{:?}", config.cleaning.merged_disabled_rules(&[])),
    );
    put("logging.dir", format!("{:?}", config.logging.dir));
    #[cfg(target_os = "linux")]
    put(
        "hotkey.backend",
        format!("{:?}", config.hotkey.effective_backend()),
    );
    // Off Linux the key is accepted and never read, so no value can differ.
    #[cfg(not(target_os = "linux"))]
    put("hotkey.backend", "ignored".to_owned());
    put("rules.user[]", config.rules.user.len().to_string());
    put("replacements", format!("{:?}", config.replacements));
    snapshot
}

#[test]
fn accepted_keys_are_listed_per_table() {
    // A few spot checks keep the derivation itself honest: if the serde error
    // format changed, every other test here would pass vacuously.
    let accepted = accepted_key_paths();
    for key in [
        "daemon.model",
        "daemon.transcript_history",
        "cleaning.disabled_rules",
        "logging.dir",
        "hotkey.backend",
        "rules.user[].name",
        "rules.user[].position",
        "replacements",
    ] {
        assert!(accepted.contains(key), "{key} missing from {accepted:?}");
    }
}

/// Assert that a config document names every accepted key and no unknown keys.
fn assert_documents_accepted_keys(label: &str, text: &str) {
    let accepted = accepted_key_paths();
    let documented = documented_key_paths(text);
    let undocumented: Vec<_> = accepted.difference(&documented).collect();
    let unknown: Vec<_> = documented.difference(&accepted).collect();
    assert!(
        undocumented.is_empty() && unknown.is_empty(),
        "{label} is out of step with the schema\n  accepted but not documented: {undocumented:?}\n  documented but not accepted: {unknown:?}"
    );
}

#[test]
fn reference_documents_exactly_the_accepted_keys() {
    assert_documents_accepted_keys("docs/config_reference.toml", REFERENCE);
}

#[test]
fn qwen_context_settings_resolve_defaults_and_explicit_values() {
    let defaults = QwenConfig::default();
    assert!(!defaults.context_on_default_hotkey());
    assert_eq!(defaults.context_dictations(), 3);
    assert_eq!(defaults.context_max_age_minutes(), 10);

    let path = write_fixture(
        "qwen-context",
        "[qwen]\ncontext_on_default_hotkey = true\ncontext_dictations = 0\ncontext_max_age_minutes = 20\n",
    );
    let config = load_from_path(&path).unwrap();
    assert!(config.qwen.context_on_default_hotkey());
    assert_eq!(config.qwen.context_dictations(), 0);
    assert_eq!(config.qwen.context_max_age_minutes(), 20);

    for value in ["0", "-1", "1.5", "9223372036854775807"] {
        let path = write_fixture(
            "bad-context-age",
            &format!("[qwen]\ncontext_max_age_minutes = {value}\n"),
        );
        let message = format!("{:#}", load_from_path(&path).unwrap_err());
        assert!(message.contains("context_max_age_minutes"), "{message}");
        assert!(message.contains(&path.display().to_string()), "{message}");
    }
}

#[test]
fn model_idle_config_accepts_zero_and_rejects_invalid_durations() {
    for minutes in [0, 1, 10, i64::MAX as u64] {
        let path = write_fixture(
            "idle-valid",
            &format!("[daemon]\nmodel_idle_minutes = {minutes}\n"),
        );
        assert_eq!(
            load_from_path(&path).unwrap().daemon.model_idle_minutes,
            Some(minutes)
        );
    }
    for raw in ["-1", "1.5", "9223372036854775808", "\"ten\""] {
        let path = write_fixture(
            "idle-invalid",
            &format!("[daemon]\nmodel_idle_minutes = {raw}\n"),
        );
        let message = format!("{:#}", load_from_path(&path).unwrap_err());
        assert!(message.contains("model_idle_minutes"), "{message}");
        assert!(message.contains(&path.display().to_string()), "{message}");
    }
}

#[test]
fn template_documents_exactly_the_accepted_keys() {
    assert_documents_accepted_keys("config::TEMPLATE", TEMPLATE);

    assert_model_alternatives_load("template-uncommented", TEMPLATE);
}

#[test]
fn reference_loads_and_every_value_is_the_default() {
    let path = write_fixture("reference", REFERENCE);
    let loaded = load_from_path(&path).expect("docs/config_reference.toml must load as written");
    assert_eq!(
        effective_snapshot(&loaded),
        effective_snapshot(&ConfigFile::default()),
        "a value set in docs/config_reference.toml differs from the program default"
    );
    for &preset in ModelPreset::value_variants() {
        let mut loaded =
            load_from_path(&path).expect("docs/config_reference.toml must load as written");
        loaded.daemon.model_preset = Some(preset);
        let mut defaults = ConfigFile::default();
        defaults.daemon.model_preset = Some(preset);
        assert_eq!(
            effective_snapshot(&loaded),
            effective_snapshot(&defaults),
            "a value set in docs/config_reference.toml overrides a default for {preset:?}"
        );
    }
}

#[test]
fn reference_examples_load_once_uncommented() {
    let loaded = assert_model_alternatives_load("reference-uncommented", REFERENCE);
    assert_eq!(
        loaded.rules.user.len(),
        1,
        "one example [[rules.user]] entry"
    );
}

/// Validate path and preset examples separately, since they are alternatives.
fn assert_model_alternatives_load(name: &str, text: &str) -> ConfigFile {
    let text = uncomment_examples(text);
    let mut value: toml::Table = text.parse().unwrap();
    let daemon = value.get_mut("daemon").unwrap().as_table_mut().unwrap();
    let path = daemon.remove("model");
    let preset = daemon.remove("model_preset");
    let quantize = daemon.remove("quantize");
    let mut loaded = None;
    for (key, selected) in [("model", path), ("model_preset", preset)] {
        let mut alternative = value.clone();
        if key == "model_preset" {
            if let Some(quantize) = &quantize {
                alternative
                    .get_mut("daemon")
                    .unwrap()
                    .as_table_mut()
                    .unwrap()
                    .insert("quantize".to_owned(), quantize.clone());
            }
        }
        if let Some(selected) = selected {
            alternative
                .get_mut("daemon")
                .unwrap()
                .as_table_mut()
                .unwrap()
                .insert(key.to_owned(), selected);
        }
        let path = write_fixture(
            &format!("{name}-{key}"),
            &toml::to_string(&alternative).unwrap(),
        );
        loaded = Some(load_from_path(&path).expect("each model example must load separately"));
    }
    loaded.unwrap()
}

#[test]
fn effective_snapshot_covers_every_key() {
    let covered: BTreeSet<String> = effective_snapshot(&ConfigFile::default())
        .keys()
        .map(|key| (*key).to_owned())
        .collect();
    let accepted: BTreeSet<String> = accepted_key_paths()
        .into_iter()
        .map(|key| match key.split_once("[].") {
            Some((array, _)) => format!("{array}[]"),
            None => key,
        })
        .collect();
    assert_eq!(
        covered, accepted,
        "effective_snapshot must report one entry per accepted key, so a new key cannot skip the default check"
    );
}

/// Return the strings a user types for every variant of a `ValueEnum`.
fn variant_names<T: ValueEnum>() -> Vec<String> {
    T::value_variants()
        .iter()
        .map(|variant| {
            variant
                .to_possible_value()
                .expect("every variant has a possible value")
                .get_name()
                .to_owned()
        })
        .collect()
}

/// Assert that the type line above `key` quotes every value in `values`.
fn assert_values_listed(key: &str, values: &[String]) {
    let blocks = key_blocks(REFERENCE);
    let type_line = blocks
        .get(key)
        .unwrap_or_else(|| panic!("{key}: not documented"))
        .first_line()
        .to_owned();
    for value in values {
        assert!(
            type_line.contains(&format!("\"{value}\"")),
            "{key}: valid value \"{value}\" is not in its type line: {type_line}"
        );
    }
}

#[test]
fn closed_value_sets_are_fully_enumerated() {
    assert_values_listed("daemon.model_preset", &variant_names::<ModelPreset>());
    assert_values_listed("daemon.quantize", &variant_names::<ModelQuantization>());
    assert_values_listed("daemon.device", &variant_names::<DeviceMode>());
    assert_values_listed("daemon.paste_mode", &variant_names::<PasteMode>());
    assert_values_listed("cohere.transcript_mode", &variant_names::<TranscriptMode>());
    #[cfg(target_os = "linux")]
    assert_values_listed(
        "daemon.insertion_backend",
        &variant_names::<crate::daemon::desktop::linux_insertion::InsertionBackend>(),
    );
    assert_values_listed("cleaning.profile", &variant_names::<CleaningProfile>());
    assert_values_listed(
        "rules.user[].position",
        &variant_names::<parakit::rules::RulePosition>(),
    );
}

#[cfg(target_os = "linux")]
#[test]
fn hotkey_backend_values_are_fully_enumerated() {
    assert_values_listed("hotkey.backend", &variant_names::<HotkeyBackend>());
}

#[test]
fn example_loads_and_uses_only_documented_keys() {
    let path = write_fixture("example", EXAMPLE);
    load_from_path(&path).expect("docs/example.toml must load as written");

    let documented = documented_key_paths(REFERENCE);
    for key in set_key_paths(EXAMPLE) {
        assert!(
            documented.contains(&key),
            "docs/example.toml sets {key}, which docs/config_reference.toml does not document"
        );
    }
}

#[test]
fn configuration_guide_sample_matches_the_example() {
    let marker = "```toml\n";
    let start = CONFIGURATION_GUIDE
        .find(marker)
        .expect("docs/configuration.md has a toml sample")
        + marker.len();
    let end = start
        + CONFIGURATION_GUIDE[start..]
            .find("```")
            .expect("the toml sample is closed");
    let sample: toml::Table = CONFIGURATION_GUIDE[start..end]
        .parse()
        .expect("the sample in docs/configuration.md is valid TOML");
    let example: toml::Table = EXAMPLE.parse().expect("docs/example.toml is valid TOML");
    assert_eq!(
        sample, example,
        "the first toml sample in docs/configuration.md must equal docs/example.toml"
    );
}
