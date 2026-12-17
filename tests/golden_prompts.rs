use audio_decoder_bot::ai::prompts;

/// Порт процедуры §6 `MIGRATION_PLAN.md` — промпты должны совпадать
/// с выгрузкой из Python **побайтово**.
#[test]
fn tone_prompt_matches_python_fixture() {
    let fixture = include_str!("fixtures/prompts/tone.txt");
    assert_eq!(prompts::TONE_SYSTEM_PROMPT, fixture);
}

#[test]
fn checker_prompt_matches_python_fixture() {
    let fixture = include_str!("fixtures/prompts/checker.txt");
    assert_eq!(prompts::CHECKER_SYSTEM_PROMPT, fixture);
}

#[test]
fn summary_prompt_matches_python_fixture() {
    let fixture = include_str!("fixtures/prompts/summary.txt");
    assert_eq!(prompts::SUMMARY_SYSTEM_PROMPT, fixture);
}

#[test]
fn reply_draft_prompt_matches_python_fixture() {
    let fixture = include_str!("fixtures/prompts/reply_draft.txt");
    assert_eq!(prompts::REPLY_DRAFT_PROMPT, fixture);
}
