# Cleaning Rules

Parakit's text rules run after ASR and before insertion, enabled by default for every model.

## Language

Built-in rules assume English. Model language hints and automatic language detection do not disable them. Parakit's current inference path does not receive a reliable detected language from Parakeet, Qwen, or Cohere, so it does not switch rules based on the speech language.

For non-English dictation, pass `--no-cleaning` or set `enabled = false` in `[cleaning]`. That also skips user rules and word replacements. To keep selected formatting, [preview representative text and disable individual passes](#inspect-and-test). For example, `filled-pauses` removes the Portuguese article `um` from `Li um livro.`.

## Word Replacements

Open the file with `parakit config edit`. If it already has a `[replacements]` table, add the two assignments under its heading. Otherwise add the whole block. Put the word parakit transcribes on the left and the desired text on the right.

```toml
[replacements]
quan = "Qwen"
rust = { replacement = "Rust", case_sensitive = true }
```

Save the file, then preview the plain-string and exact-case replacements. See `[replacements]` in the [config reference](config_reference.toml) for the matching rules.

```bash
parakit rules test "Try QUAN, quandary, rust and RUST"
```

With default cleaning settings, the `Clean:` line reads `Try Qwen, quandary, Rust and RUST`. Sentence capitalization runs before exact-case matching, so lowercase `rust` at the start of a sentence can arrive as `Rust`. A correction cannot trigger another correction in the same pass. For example, `quan = "Qwen"` produces `Qwen` even if a separate entry maps `qwen` to `qwen3`.

Follow the [config validation and reload workflow](configuration.md#validation-and-recovery). Find individual corrections by name, such as `replace-word:quan`, in the [rule list](#inspect-and-test) and [transcription logs](logging.md#transcription-record-fields). Use [regex rules](#user-rules) for phrases and patterns.

## Profiles

When Parakit's text rules are enabled, the default `safe` profile applies common formatting and spelling repairs. The `aggressive` profile also removes leading discourse markers and contextual uses of phrases such as `like` and `you know`. Those edits can change emphasis or meaning.

```bash
parakit start --cleaning-profile aggressive
```

The default rules drop a single final period for messaging. They keep a final `?`, `!`, or ellipsis. Use the following command to retain periods in prose.

```bash
parakit start --keep-trailing-period
```

## Built-in Rules

### Function-word Punctuation

Both profiles include `merge-sentence-breaks` and `function-word-commas`. [Disable individual passes](#inspect-and-test).

The passes consult closed grammatical classes only (conjunctions, articles and possessives, pronouns, prepositions, wh-words, auxiliaries), and a mark goes only when those words show that the sentence continues. A boundary that only ordinary vocabulary could settle, such as an adjective split from its noun (`Logical. Pieces`), stays as transcribed. A token in all capitals (`OR`, `IT`, `US`, `WHO`) is an abbreviation rather than a function word, so `We moved to Portland, OR. The new job starts Monday` keeps its period and `Talk to the. IT team` merges.

Sentence merging removes a period after a word that cannot end a sentence. A coordinator or a subordinator such as `because` or `if` joins whatever follows, as in `and. Fails` and `because. The roof leaked`, except that different consecutive coordinators such as `but. And` keep their boundary. An article or possessive joins an ordinary word (`the. Larger file`) but not a function word or a word set off by a comma, so `the. They are late` and `the. Sorry, the big one` keep their periods.

Question marks merge only after conjunctions and those articles and possessives. When the merged question mark splits a sentence that opens as an inverted question, it moves to the end of the merged sentence, so `Do you want tea or? Coffee. I can make some` becomes `Do you want tea or coffee? I can make some`.

An ellipsis (`...` or `…`) ends a sentence and keeps its punctuation. The next sentence is read from its own start, so `Can we stop… I want the? Blue one` becomes `Can we stop… I want the blue one`.

A period after an abbreviation such as `p.m.` or `etc.` also ends a sentence before a capitalized function word. For example, `Can you get the? Report by 5 p.m. I can wait` becomes `Can you get the report by 5 p.m.? I can wait`. In `We left at 5 p.m. Can we take the? Bus`, the question starts at `Can`. Other words continue the sentence, as in `5 p.m. tomorrow`. Titles such as `Dr.` and `Mr.` always continue it.

When a question has no closing punctuation, the carried question mark goes after its last word. Quotes and brackets opened before the first letter enclose the mark, so `“Do you want tea or? Coffee”` becomes `“Do you want tea or coffee?”`. Quotes and brackets opened within the question close before the mark. For example, `Do you want tea or? Coffee from “Central Perk”` becomes `Do you want tea or coffee from “Central Perk”?`. A plural possessive also stays before the mark, as in `the cats’?`.

Closing punctuation inside a quoted phrase stays with the quote. A following lowercase word continues the question, so `Can you send the? Text “I agree.” to Sam` becomes `Can you send the text “I agree.” To Sam?`. Otherwise, the question ends with the quote and gets no added mark, as in `Can you send the? Text “I agree.” I can wait`. When the quote encloses the whole question, the carried mark replaces its final punctuation. For example, `“Do you want tea or? Coffee.” I can make some` becomes `“Do you want tea or coffee?” I can make some`.

An inverted question opens with an auxiliary (`do`, `can`, `is`) or its negative contraction (`Shouldn't`, `Can't`, `Won't`) followed by a subject: a subject pronoun, an article or possessive, `this`, `that`, `these`, `those`, or `there` (`Is the? Build ready`, `Shouldn't we take the? Train`). After `do` and `have` only a subject pronoun counts (`Do you want tea or? Coffee`), because `Do the dishes` and `Have it ready` are imperatives. Their negative contractions take any subject (`Haven't the? Tests finished yet`), since a negative imperative takes a verb (`Don't forget`). A wh-word followed by an auxiliary (`What is the? Plan`, `Why didn't the? Build run`) or with an attached `'s`, `'re`, `'ll`, or `'d` (`What's the? Plan`) opens one too.

Other sentences drop the mark, because Qwen also marks rising intonation on statements: `I went to the? Store` becomes `I went to the store`, and so do an imperative (`Do the? Dishes before bed`), a sentence that opens with a name that spells an auxiliary (`Will said the? Build failed`), and a question with an open-class subject (`Is Peter coming or? Not`). A wh-word that opens a statement (`What I need is the? Red one`) and a subject question (`Who broke the? Build`) also drop it.

A boundary that an earlier merge of the same pass removed does not cut the sentence, so `Can we take the. Train or? Bus. We could drive` becomes `Can we take the train or bus? We could drive`, while a boundary that stays does (`Can we go. I took the? Bus` becomes `Can we go. I took the bus`).

The prepositions `to`, `of`, `into`, `from`, `with`, `for`, and `without` join an article or possessive, as in `to. The previous task`. They keep the period when a wh-clause or relative clause can supply their object, as in `what they tied it to. The second rope`, and when an indefinite pronoun such as `something`, `nothing`, or `no one` is followed by an infinitive that precedes them, as in `There's nothing to be afraid of. The dog is friendly`. They also keep it after an infinitive such as `to take care of. Please help`. Adverbial particles such as `on` and nominative pronouns never merge: `Hold on. Dinner is ready`, `Then they. Painted the fence`, and `Where shall we? Let's start` stay as spoken.

The only merge into a following clause is the relative clause split after `which is`, `which are`, `which was`, `which were`, `that are`, or `that were` (`apples that are. Slightly green`). Other sentence starts, including `This works so well. Is anyone free today?`, keep their boundary.

After a merge, the next word loses its sentence-initial capital. The pass preserves `I` and its contractions, acronyms and other mixed-case tokens, dotted tokens, and English weekday and month names except `March` and `May`. Use [word replacements](#word-replacements) for personal names.

Comma removal uses the same evidence. It repairs `the, larger file` and `of, a pile` while preserving a pair of commas around an aside, as in `my, frankly, terrible advice`. Inside a noun or prepositional phrase an aside is a word or two, so only a comma within the next two words closes it. After the subject pronoun that opens a sentence, even inside quotes or brackets, an aside can be a whole phrase, as in `They, tired from the trip, went straight home`, so the next comma closes it, unless that comma comes before a coordinator, a subordinator, or a wh-word, which ends the clause (`We, went to the store, and bought milk` loses its first comma).

A comma in the next sentence or on the next line does not close it. A coordinator keeps its comma. A subordinator keeps it at the start of a sentence, and elsewhere loses it only before a pronoun subject (`because, it was raining`, but `because, the roof leaked`). Single-letter labels such as `A, then B` are left alone.

### Filled Pauses

`filled-pauses` removes the hesitation, and its mark when the words before it cannot end a sentence. `go to um. The main config` becomes `go to the main config`, and `and um. I can help` becomes `and I can help`. A wh-word also joins a following subject pronoun, so `Check what um. It can do` becomes `Check what it can do`. A question mark follows the same rule as in [sentence merging](#function-word-punctuation), so `Do you want the um? Red one` becomes `Do you want the red one?`.

After a complete phrase, a period also goes when an ordinary word resumes it, as in `Please um. Review carefully`. A new sentence that opens the same way merges too, so `That's all um. Thanks for listening` becomes `That's all thanks for listening`. The period stays before a lone word (`It works um. Thanks`), a contraction (`the report, um. Let's go`), a subject after the first word (`We shipped it um. Then we went home`), a determiner after the first word (`the tooling um. Set a goal`), and any function word. Question and exclamation marks stay, as in `Is it ready um? Yes`. A mark that stays takes the filler's place and leaves the text after it as written, so `He said "Are you ready um?"` becomes `He said "Are you ready?"`.

### Sentence Capitalization

At a sentence boundary, Parakit capitalizes the first letter of a whitespace-delimited token. Opening quotes, brackets, inverted question and exclamation marks, emphasis asterisks, and a leading dash can precede it.

The rule preserves mixed case, HTTP and HTTPS URLs, email addresses, dotted names and tokens such as `#general`, `__init__.py` and `.gitignore`. A slash alone does not protect the first letter. For example, `folder/file` becomes `Folder/file` at the start of a sentence.

Periods inside a decimal or domain do not start a sentence. Spoken `dot` and `point` remain words outside [numeric expressions](#versions-and-identifiers).

### Acronyms

Any run of two or more standalone uppercase ASCII letters separated by exactly one ASCII space collapses without separators: `O C R` becomes `OCR`. There is no acronym allowlist. [Stutter handling runs first](#rule-order), so `I I think` becomes `I think`.

### Numbers

English cardinal and ordinal recognition uses [`text2num`](https://crates.io/crates/text2num). Quantities, versions, years, identifiers, and sizes share one classification pass. Each [numeric control](#numeric-controls-and-migration) can be disabled individually.

The numeric rules keep paths, URLs, email addresses and dotted names together. In `Email five@example.org about seven files`, only `seven` changes to `7`. A hyphen can connect a number to a compound unit, so `twenty five-MB/s` becomes `25-MB/s`. [Sentence capitalization](#sentence-capitalization) runs separately.

#### Threshold And Adjacent Numbers

Eligible cardinal and ordinal values at or above [`cleaning.number_threshold`](config_reference.toml) render as digits. At the default, `zero` through `three` and `first` through `third` stay as produced. At `0`, every eligible standalone value converts. Adjacent groups, shared-scale bounds, and [protected quantities](#preserved-quantities-and-times) still retain their wording.

Adjacent parsed counts connected by spaces or tabs stay intact at every threshold, including mixed digits and words and a final size suffix: `GPU fifty ninety`, `one twenty eight K`, and `three 50 K` retain their wording. This also gates compaction when `spoken-numbers` is disabled. Cardinal and ordinal lists or ranges joined by commas, `and`, `or`, `to`, or `through` retain their wording when any member is below the threshold: `one, two, three, four, five` and `between three and five days` stay words at the default.

A cardinal/ordinal boundary separates runs, including across a comma: `first five hundred rows` becomes `first 500 rows`, and `first, twenty people` becomes `first, 20 people`. A comma connects even two counts of the same kind, so `on day one, twenty people` stays worded at the default.

Sentence punctuation, semicolons, line breaks, and intervening prose separate runs; nearby labels never bypass the threshold. Existing digits stay digits even within a protected list. Unknown runs containing the contextual zero aliases `oh`, `o`, or `nought`, such as `fifty oh five`, remain intact unless they form a recognized year or version. Unsupported scientific notation (`three e minus four`) also stays words. [Years](#calendar-years) and [versions](#versions-and-identifiers) use their own rendering rules.

#### Magnitudes And Parameter Counts

An explicit quantity ending in one `million` or `billion` scale keeps the scale word (`three billion` becomes `3 billion`). Bare scales, with or without an article, remain words. A compound with an explicit remainder can consume its article: `a thousand five hundred` becomes `1500`, while an ordinal keeps it (`a hundred and first time` becomes `a 101st time`).

A decimal coefficient keeps its scale words and spoken precision (`three point zero million` becomes `3.0 million`), and a count after those words starts another number. Unambiguous non-decimal compounds with multiple scales use their full-digit value. Existing digit-plus-scale forms such as `5 hundred` or `5 hundred thousand` retain their value and wording instead of being reparsed as two numbers.

After a scale word, `and` separates quantities when the next has the same largest scale (`five thousand and ten thousand five hundred` becomes `5000 and 10500`); otherwise it continues the number (`one hundred and five thousand` becomes `105000`). After a count, it always separates: `twenty and five` becomes `20 and 5` when both meet the threshold.

In a connected list or range, an unscaled bound before a larger explicit scaled count can share that scale. The entire expression stays worded at every threshold: `four or five thousand dollars` and `between five and six hundred` retain their meaning. Separate explicit scales still render independently (`five hundred or six hundred` becomes `500 or 600`).

A scale takes the immediately preceding count as its coefficient. Separate adjacent counts stay intact (`two hundred three hundred`); ambiguous coefficient boundaries or stacked scales also remain words, as in `one hundred twenty three hundred` and `fifteen hundred thousand`. Sign words such as `minus` and `negative` retain their wording while eligible numbers follow the ordinary rules.

`size-suffixes` compacts written counts and explicit `thousand`/`million`/`billion` quantities to exact `K`/`M`/`B` notation, keeping a decimal coefficient before one scale with that scale's suffix (`1.55 billion parameters` becomes `1.55B parameters`); `trillion` retains its wording. An explicit uppercase suffix binds one eligible count, including its scale (`a hundred K` becomes `100K`). Independent counts never concatenate, protected mixed runs stay intact, and digit-by-digit decimals remain one expression (`two point five seven B` becomes `2.57B`). Disable this control for the general quantity rendering.

Spoken cardinal counts require `spoken-numbers`: disabling it keeps `a seven B model` as words, while existing `7 B` can still become `7B`. Decimals rendered by an enabled `spoken-versions` pass also remain eligible.

A matching scale and suffix drop the redundant scale (`2.5 million M` becomes `2.5M`). A mismatched suffix folds an integer coefficient unless the number ends in a scale larger than the suffix; scales earlier in the integer do not count (`5 hundred K` becomes `500K`, `one thousand twenty four K` becomes `1024K`, and `five hundred billion K` becomes `500 billion K`). A decimal coefficient of a mismatched scale stays spaced, preserving `2.2 hundred K` and `2.5 million B`; a scale inside the whole part of a decimal does not count (`one hundred point five K` becomes `100.5K`).

#### Preserved Quantities And Times

At every threshold and in both profiles, indefinite quantities preserve wording, capitalization, and adjacent punctuation. These include plural magnitudes (`tens` through `trillions`) outside [identifiers](#versions-and-identifiers), as in `nineteen hundreds`, and qualified scale compounds such as `a few hundred-thousand`. Fractions with numerators, articles, `of`, or a mixed-number `and` also stay in words, as in `half a million`, `a third of a million`, and `two and a half million`.

A zero coefficient before a scale also stays in words, including any additive remainder. A zero fraction digit is part of the decimal, so `2 point five zero thousand` becomes `2.50 thousand`.

Fractions before ordinary nouns are protected too (`five hundredths of a second`), while genuine ordinals follow the threshold (`the five hundredth customer` becomes `the 500th customer`).

A separate exact quantity before an indefinite phrase still follows the threshold (`year two thousand a few hundred` becomes `year 2000 a few hundred`). A count joined to a fraction by `and` stays with it, including after `both` or `between`. Without punctuation, a following article-plus-scale phrase can belong to the fraction even after an ordinal; a comma separates it: `six quarters a million` stays intact, but `six quarters, a million` becomes `6 quarters, a million`. Other enabled cleanup still applies.

After a number, `second` usually means a unit of time. For example, `the thirty second timeout` becomes `the 30 second timeout`. The unit also survives in `one second`, `the fifth second`, `per second`, `split-second` and elapsed times in `seconds`.

A compound ordinal can end the phrase or precede punctuation, `of` or a calendar word (`day`, `week`, `month`, `year`, `decade`, `century`, `millennium` or their plurals). A preceding month or `and` immediately before `second` also selects the ordinal. Examples include `May 22nd` for `May twenty second`, `the 102nd file` for `the one hundred and second file` and `the 22nd century` for `the twenty second century`.

When `every`, `each`, `per`, `a` or `an` precedes the whole numeric phrase, Parakit keeps the duration even at phrase end. The month, calendar word, `of` and `and` cues take precedence. A definite article alone does not select the ordinal. Ordinals, including lists, follow the threshold.

Single-count clock expressions have no separate threshold bypass: `five o'clock` becomes `5 o'clock`, while `two o'clock` stays words at the default.

Hour/minute pairs follow the same adjacent-count protection as other groups: `at seven thirty pm`, `at 7 thirty pm`, and `use five thirty files` stay intact at every threshold.

#### Calendar Years

`Nineteen` or `twenty` followed by a two-digit count, or by a contextual zero alias and a digit, renders as one year without cue words: `twenty twenty six` becomes `2026`, and `nineteen oh five` becomes `1905`. Earlier century pairs such as `fourteen ninety two` stay intact.

A pair needs at least one spoken component; existing `20 22` stays separate. Pairs inside longer adjacent numeric runs also stay separate. A preceding ordinal day or joined identifier starts a separate run.

A following time, measurement, or currency unit, recognized unit abbreviation, meridiem, or uppercase `K`/`M`/`B` blocks joining. This includes compound units and labels after a hyphen. For example, `twenty thirty kW.h` and `twenty twenty five-km/h` stay in words. Unrelated abbreviations such as `TV` and ordinary prose allow joining. Each pair is classified independently, so `in twenty twenty five and twenty twenty` becomes `in 2025 and 2020`.

Date days, identifier counts, and scale-based years use the ordinary threshold: `April first, twenty twenty four` becomes `April first, 2024`, while `two thousand twenty two` becomes `2022` at the default.

#### Versions And Identifiers

Multi-point versions render component by component with periods, regardless of the prose threshold or a version cue: `Ubuntu twenty two point zero four point three` becomes `Ubuntu 22.04.3`. Digit-by-digit components retain their digits, including leading zeros; `two point zero three point zero` becomes `2.03.0`, and a single decimal such as `three point one four one five` becomes `3.1415`. Punctuation separates decimal values (`two point zero, three point zero` becomes `2.0, 3.0`).

Version bases use ordinary cardinal parsing, preserving the boundary between adjacent independent counts. There is no special joining of a base spoken digit by digit. Ordinary versions can have four or more components (`one point two point three point four` becomes `1.2.3.4`).

Numeric prefixes use the same component parsing (`Version 2 point zero five` becomes `Version 2.05`). Before `hundred` or `thousand`, the last spaced digit of a digit-by-digit fraction starts a separate coefficient unless that digit or the first digit is zero (`2 point five two thousand` becomes `2.5 2000`, `one point two zero thousand` becomes `1.20 thousand`); before `million` and larger scales the fraction stays whole (`2 point five two million` becomes `2.52 million`). Standalone `V` or `v` joins a dotted version as lowercase `v`.

`numeric-identifiers` joins an uppercase single letter or `SM` to one complete numeric run. It leaves `I` separate and joins `A` only in a counted plural. For example, `Two A 100 s` becomes `Two A100s`, while `A 100 s timer` keeps its spaces.

A letter attached to the preceding number stays there, as in `5H 100 s`. A spaced plural `s` must stand alone, so `H 100 s3` becomes `H100 s3`.

The numeric run may be existing digits or output eligible for `spoken-numbers` or `spoken-versions`. The normal threshold applies. At the default, `Q five` becomes `Q5`, while `Q two` and the adjacent group `SM eight nine` stay intact. Other two-letter stems do not join (`FP thirty two` becomes `FP 32`). With `spoken-numbers` disabled, existing `Q 2` can still become `Q2`.

A separate `K`, `M`, or `B` can start an identifier after a count. Both `eight B three hundred s` and `eight B three hundreds` become `8 B300s`. A spoken whole hundred also works before a noun, so `eight B three hundred cards` becomes `8 B300 cards`. Attached digits in `eight B300 cards` give the same result. A following unit keeps `eight B three hundred-GB cards` intact. The size in `an eight B model` becomes `8B`, and the ambiguous `8 B 300` stays separate.

In `H one hundred and five B300s`, `five` could be part of the first model number or a count of the second model. Parakit preserves the ambiguous wording. Writing the first number as digits makes the boundary clear, so `four H 100 and five B300s` becomes `4 H100 and 5 B300s`.

#### Numeric Controls And Migration

The five numeric controls report hits separately. Use their names to [disable individual passes](#inspect-and-test).

| Control | Rendering |
| --- | --- |
| `spoken-numbers` | [Cardinals and ordinals](#threshold-and-adjacent-numbers) |
| `spoken-versions` | [Decimals and versions](#versions-and-identifiers) |
| `calendar-years` | [Century-pair years](#calendar-years) |
| `numeric-identifiers` | [Identifiers](#versions-and-identifiers) |
| `size-suffixes` | [Sizes and parameter counts](#magnitudes-and-parameter-counts) |

The former eight numeric passes have been replaced by these five controls. Update existing disabled-rule settings using this mapping; removed names have no aliases and fail configuration validation:

| Previous control | Current control |
| --- | --- |
| `spoken-numbers` | `spoken-numbers` for quantities; `spoken-versions` for decimals. Disable the new `calendar-years` control too to retain separate century-pair counts. |
| `spoken-version-numbers`, `numeric-point-suffixes`, `compact-version-prefix` | `spoken-versions` |
| `compact-short-identifier` | `numeric-identifiers` |
| `numeric-identifier-groups` | Removed; adjacent digit groups remain separate. |
| `compact-parameter-counts`, `numeric-magnitude-suffixes` | `size-suffixes` |

Check migrated settings with the [edit and validation workflow](configuration.md#validation-and-recovery).

### Casual Forms And Stutters

Safe casual-form normalization expands `gonna`/`gunna` to `going to`, `gotta` to `got to`, `wanna`/`wana` to `want to`, `kinda` to `kind of`, and `gimme` to `give me`. The complete tag question `, right?` becomes a period; ordinary questions such as `Is that right?` stay unchanged. The [terminal-period setting](#profiles) applies to the replacement.

Dangling-connective removal drops final `so`, `but`, `and`, `or`, or `because` case-insensitively only when punctuation remains underneath. It preserves `.`, `!`, and `?`, promotes `,`, `;`, or `:` to `.`, and can remove a chain (`It works. And so.` becomes `It works.` before terminal-period handling). Without that boundary, `I like cats and dogs and` stays unchanged because the unfinished thought is ambiguous.

`stutter-safe-words` collapses adjacent identical words case-insensitively, keeping the first spelling (`where where` becomes `where`). A pronoun restarted as its contraction keeps the suffix (`it it's` becomes `it's`). Punctuation and line breaks preserve repetitions. Numbers, spelling letters other than `I`/`a`, and [built-in exceptions](../src/rules/stutters.rs) remain intact. Exceptions include idioms and intensifiers (`hee`, `bang`, `poo`, `very`) and symbol words such as `plus`, `dash`, and `slash`.

Both profiles preserve `her her` in `I gave her her keys back` and collapse repeated `a` and `is`. The aggressive `stutter-ambiguous-words` pass also collapses `that`, `had`, `do`, `can`, and `no`.

Use `repetition_exceptions` to preserve deliberate repeats that `stutter-safe-words` would collapse, such as `tomato tomato`. The aggressive repeated-word pass runs independently.

```toml
[cleaning]
repetition_exceptions = ["tomato", "paddle", "chinny chin chin"]
```

See the [config reference](config_reference.toml) for the accepted word and phrase syntax.

Three passes cover partial starts and pronoun restarts. `stutter-i` collapses repeated `i` to `I`. `contracted-have-restart` handles starts such as `I've I already have`. `repeated-prefix-stutter` removes repeated letters or `sh`/`th`/`ch` starts before a matching word.

## Inspect And Test

`rules list` shows which passes are active and displays the engine and tier for each built-in pass. `rules test` prints the cleaned text and which rules changed it. Both commands work even with `cleaning.enabled = false`.

```bash
parakit rules list
parakit rules list --profile aggressive --keep-trailing-period
parakit rules test "um, the the G P T model is gonna work."
parakit rules test "So, it's like, you know, hard." --profile aggressive
```

Use `--profile` for previews and `--cleaning-profile` on `start`. Both accept the same trailing-period and repeatable disable-rule flags. Disabled names from the CLI are added to those in the config. This command disables two passes for a daemon run.

```bash
parakit start \
  --disable-rule spaced-acronyms \
  --disable-rule filled-pauses
```

Set the same names persistently with [`cleaning.disabled_rules`](config_reference.toml). If a bounded matcher fails, Parakit keeps the original transcript and records the [cleaning failure](logging.md#transcription-record-fields).

## Rule Order

Built-ins run in the order shown by `rules list`. Filled pauses and stutters are removed before acronyms and numeric expressions are recognized, so removing the pause in `twenty uh twenty layers` can produce `2020 layers`. Whitespace cleanup, capitalization, and final-period handling run near the end.

The list groups custom rules and word replacements at the bottom. At runtime, [custom regex rules](#user-rules) run at their configured positions and [word replacements](#word-replacements) run last.

## User Rules

For phrases or more complex matching, add a `[[rules.user]]` table per regex rule.

```toml
[[rules.user]]
name = "weights-and-biases-to-wandb"
pattern = "(?i)\\bweights and biases\\b"
replacement = "wandb"
```

See `[[rules.user]]` in the [config reference](config_reference.toml) for regex syntax and rule positions. The default position fits ordinary vocabulary substitutions. Use the same [named controls](#inspect-and-test) to disable regex rules.

### Edit Rules Without Rebuilding

To replace a built-in rule, disable it and add a differently named regex rule. Then [validate and reload the config](configuration.md#validation-and-recovery).

## Regression Workflow

To diagnose a built-in pass or test a fix with saved transcripts, use the [cleaning regression workflow](dev/quality.md#cleaning-corpus-replay).
