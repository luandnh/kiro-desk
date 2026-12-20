use serde_json::{Map, Value, json};

/// Maximum options per question.
pub const MAX_OPTIONS: usize = 6;

/// Maximum independent questions in one `show_choice` call.
pub const MAX_QUESTIONS: usize = 3;

const ANSWERED: &str = "The user answered:";
const REPLIED: &str = "The user replied instead of picking: ";
const SKIPPED: &str = "The user skipped the questions";
const SKIP_MARK: &str = "(skipped)";

/// The answer to each question in order; `None` for one the user skipped.
pub type ChoiceAnswers = Vec<Option<String>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceResult {
    Answers(ChoiceAnswers),
    Reply(String),
    Skipped,
}

fn options_problem(options: Option<&Value>, at: &str) -> Option<String> {
    let Some(Value::Array(arr)) = options else {
        return Some(format!("{at}options needs at least two options."));
    };
    if arr.len() < 2 {
        return Some(format!("{at}options needs at least two options."));
    }
    if arr.len() > MAX_OPTIONS {
        return Some(format!(
            "{at}options has {}; at most {MAX_OPTIONS} fit on screen.",
            arr.len()
        ));
    }
    for (i, raw) in arr.iter().enumerate() {
        let Some(obj) = raw.as_object() else {
            return Some(format!("{at}options[{i}] must be an object."));
        };
        let valid_label = obj
            .get("label")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !valid_label {
            return Some(format!(
                "{at}options[{i}].label is required and must be a short phrase."
            ));
        }
        if let Some(prompt) = obj.get("prompt")
            && !prompt.is_string()
        {
            return Some(format!(
                "{at}options[{i}].prompt must be a string when given."
            ));
        }
    }
    None
}

/// Human-readable problem, or `None` when the data is usable.
pub fn validate_choice(data: &Value) -> Option<String> {
    let Some(obj) = data.as_object() else {
        return Some("arguments must be an object.".to_string());
    };
    let Some(Value::Array(qs)) = obj.get("questions") else {
        return Some(
            "questions is required: one to three questions, each with its options.".to_string(),
        );
    };
    if qs.is_empty() {
        return Some(
            "questions is required: one to three questions, each with its options.".to_string(),
        );
    }
    if qs.len() > MAX_QUESTIONS {
        return Some(format!(
            "questions has {}; ask at most {MAX_QUESTIONS} at once.",
            qs.len()
        ));
    }
    for (i, raw) in qs.iter().enumerate() {
        let at = format!("questions[{i}].");
        let Some(q) = raw.as_object() else {
            return Some(format!("questions[{i}] must be an object."));
        };
        let valid_question = q
            .get("question")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !valid_question {
            return Some(format!(
                "{at}question is required: what you are asking the user to decide."
            ));
        }
        if let Some(problem) = options_problem(q.get("options"), &at) {
            return Some(problem);
        }
    }
    None
}

/// The question texts of validated arguments, in order.
pub fn question_texts(args: &Map<String, Value>) -> Vec<String> {
    args.get("questions")
        .and_then(Value::as_array)
        .map(|qs| {
            qs.iter()
                .filter_map(|q| q.get("question").and_then(Value::as_str))
                .map(|s| s.trim().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Encodes structured choice answers into the elicitation `answer` JSON string.
pub fn encode_choice_answers(answers: &[Option<String>]) -> String {
    json!({ "answers": answers }).to_string()
}

/// Decodes structured answers from an elicitation `answer`, or `None` when it is a typed reply instead.
pub fn decode_choice_answers(raw: &str, count: usize) -> Option<ChoiceAnswers> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let arr = parsed.get("answers")?.as_array()?;
    if arr.len() != count {
        return None;
    }
    let out = arr
        .iter()
        .map(|x| {
            x.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .collect();
    Some(out)
}

/// Collapses newlines and surrounding whitespace to a single space, matching `/\s*\n\s*/g`.
pub fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, part) in text.split('\n').enumerate() {
        let trimmed = part.trim();
        if idx > 0 {
            if !out.is_empty() && !trimmed.is_empty() {
                out.push(' ');
            } else if !out.is_empty() && trimmed.is_empty() {
                // Skip blank trailing fragments; will be trimmed at the end.
            }
        }
        out.push_str(trimmed);
    }
    out.trim().to_string()
}

/// The tool result for answers to `questions`, one line each.
pub fn format_choice_answers(questions: &[String], answers: &[Option<String>]) -> String {
    let mut lines = Vec::with_capacity(questions.len() + 1);
    lines.push(ANSWERED.to_string());
    for (i, q) in questions.iter().enumerate() {
        let ans = answers
            .get(i)
            .and_then(|a| a.as_deref())
            .filter(|s| !s.is_empty())
            .map(one_line)
            .unwrap_or_else(|| SKIP_MARK.to_string());
        lines.push(format!("- {} → {ans}", one_line(q)));
    }
    lines.join("\n")
}

pub fn format_choice_reply(text: &str) -> String {
    format!("{REPLIED}{text}")
}

pub fn format_choice_skipped() -> String {
    format!("{SKIPPED}. Carry on using your own judgement.")
}

/// Parses what a `show_choice` tool result says the user did, or `None` for a call closed without one.
pub fn parse_choice_result(text: &str, questions: &[String]) -> Option<ChoiceResult> {
    if let Some(rest) = text.strip_prefix(REPLIED) {
        return Some(ChoiceResult::Reply(rest.trim().to_string()));
    }
    if text.starts_with(SKIPPED) {
        return Some(ChoiceResult::Skipped);
    }
    let rest = text.strip_prefix(ANSWERED)?;
    let lines: Vec<&str> = rest.split('\n').filter(|l| l.starts_with("- ")).collect();
    let answers = questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let head = format!("- {} → ", one_line(q));
            let val = lines
                .get(i)
                .and_then(|line| line.strip_prefix(&head))
                .map(str::trim)
                .unwrap_or("");
            if val.is_empty() || val == SKIP_MARK {
                None
            } else {
                Some(val.to_string())
            }
        })
        .collect();
    Some(ChoiceResult::Answers(answers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(question: &str, options: Value) -> Value {
        json!({ "question": question, "options": options })
    }

    #[test]
    fn accepts_one_to_three_questions() {
        let two = json!([{ "label": "A" }, { "label": "B" }]);
        assert_eq!(
            validate_choice(&json!({ "questions": [q("Which?", two.clone())] })),
            None
        );
        assert_eq!(
            validate_choice(&json!({
                "questions": [q("Which?", two.clone()), q("And?", two.clone()), q("Then?", two)]
            })),
            None
        );
    }

    #[test]
    fn rejects_invalid_question_and_option_counts_and_shapes() {
        let two = json!([{ "label": "A" }, { "label": "B" }]);
        assert!(
            validate_choice(&json!({ "questions": [] }))
                .unwrap()
                .contains("one to three")
        );
        assert!(
            validate_choice(&json!({
                "questions": [q("1?", two.clone()), q("2?", two.clone()), q("3?", two.clone()), q("4?", two.clone())]
            }))
            .unwrap()
            .contains("at most 3")
        );
        assert!(
            validate_choice(&json!({
                "questions": [q("Which?", json!([{ "label": "A" }]))]
            }))
            .unwrap()
            .contains("two options")
        );
        let seven: Vec<Value> = (0..7)
            .map(|i| json!({ "label": format!("o{i}") }))
            .collect();
        assert!(
            validate_choice(&json!({
                "questions": [q("Which?", Value::Array(seven))]
            }))
            .unwrap()
            .contains("at most 6")
        );
        assert!(
            validate_choice(&json!({
                "questions": [
                    q("Which?", two.clone()),
                    q("And?", json!([{ "label": "A" }, { "prompt": "no label" }]))
                ]
            }))
            .unwrap()
            .contains("questions[1].options[1].label")
        );
        assert!(
            validate_choice(&json!({
                "questions": [q(" ", two)]
            }))
            .unwrap()
            .contains("questions[0].question")
        );
    }

    #[test]
    fn encodes_decodes_formats_and_parses_choice_results() {
        let questions = vec!["Which layout?".to_string(), "How wide?".to_string()];
        let answers = vec![Some("Use one column".to_string()), None];
        let encoded = encode_choice_answers(&answers);
        assert_eq!(decode_choice_answers(&encoded, 2), Some(answers.clone()));
        assert_eq!(decode_choice_answers("A grid instead", 2), None);

        let formatted = format_choice_answers(&questions, &answers);
        assert_eq!(
            formatted,
            "The user answered:\n- Which layout? → Use one column\n- How wide? → (skipped)"
        );
        assert_eq!(
            parse_choice_result(&formatted, &questions),
            Some(ChoiceResult::Answers(answers))
        );
        assert_eq!(
            parse_choice_result(&format_choice_reply("A grid"), &questions),
            Some(ChoiceResult::Reply("A grid".to_string()))
        );
        assert_eq!(
            parse_choice_result(&format_choice_skipped(), &questions),
            Some(ChoiceResult::Skipped)
        );
        assert_eq!(
            parse_choice_result("The questions were closed without an answer.", &questions),
            None
        );
    }
}
