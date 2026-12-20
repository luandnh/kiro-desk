/// Longest title worth showing in the sidebar before it is cut off anyway.
pub const MAX_TITLE: usize = 60;

/// A session with no name and no content yet.
pub const UNNAMED_SESSION: &str = "New session";

/// Prefix for the machine-facing attachments line injected into prompts.
pub const ATTACHMENTS_PREFIX: &str = "Attached files: ";

/// The message text with the auto-generated attachments line removed.
pub fn strip_attachments_line(text: &str) -> String {
    text.split('\n')
        .filter(|line| !line.starts_with(ATTACHMENTS_PREFIX))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Replaces fenced code blocks (` ```...``` `) with a single space, matching `/```[\s\S]*?```/g`.
fn strip_fenced_code_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        let after_open = &rest[start + 3..];
        if let Some(end) = after_open.find("```") {
            out.push_str(&rest[..start]);
            out.push(' ');
            rest = &after_open[end + 3..];
        } else {
            break;
        }
    }
    out.push_str(rest);
    out
}

fn trim_trailing_punctuation(s: &str) -> &str {
    s.trim_end_matches(['.', ',', ';', ':', '!', '?'])
}

/// A session title from its first prompt. Empty when the prompt has no words to use —
/// e.g. an image with no text — so the caller can leave any existing name alone rather
/// than blanking it.
pub fn title_from_prompt(text_blocks: &[&str]) -> String {
    let joined = text_blocks.join("\n");
    let stripped = strip_attachments_line(&joined);
    let without_code = strip_fenced_code_blocks(&stripped);
    let words = without_code
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if words.is_empty() {
        return String::new();
    }

    let chars: Vec<char> = words.chars().collect();
    if chars.len() <= MAX_TITLE {
        return trim_trailing_punctuation(&words).to_string();
    }

    // Cut at a word boundary rather than mid-word, then mark the cut.
    let cut: String = chars[..MAX_TITLE].iter().collect();
    let last_space_chars = chars[..MAX_TITLE].iter().rposition(|&c| c == ' ');
    let prefix = match last_space_chars {
        Some(idx) if idx > MAX_TITLE / 2 => chars[..idx].iter().collect::<String>(),
        _ => cut,
    };
    format!("{}…", trim_trailing_punctuation(&prefix))
}

/// A title fit to store, from anywhere: one line, trimmed, capped at what the sidebar shows.
pub fn sanitize_title(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TITLE)
        .collect()
}

/// Inputs to [`resolve_session_title`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SessionTitleParts<'a> {
    pub override_title: Option<&'a str>,
    pub kiro_title: Option<&'a str>,
    pub first_prompt: Option<&'a str>,
    pub folder: Option<&'a str>,
}

/// The single decision about what a session is called, matching `shared/src/titles.ts`:
/// 1. user's rename (`override_title`)
/// 2. kiro's own title (`kiro_title`)
/// 3. first prompt (`first_prompt`)
/// 4. folder it works in (`folder`)
/// 5. `"New session"`
pub fn resolve_session_title(parts: SessionTitleParts<'_>) -> String {
    if let Some(s) = parts.override_title {
        let clean = sanitize_title(s);
        if !clean.is_empty() {
            return clean;
        }
    }
    if let Some(s) = parts.kiro_title {
        let clean = sanitize_title(s);
        if !clean.is_empty() {
            return clean;
        }
    }
    if let Some(prompt) = parts.first_prompt {
        let from_prompt = title_from_prompt(&[prompt]);
        if !from_prompt.is_empty() {
            return from_prompt;
        }
    }
    if let Some(folder) = parts.folder {
        let clean = sanitize_title(folder);
        if !clean.is_empty() {
            return clean;
        }
    }
    UNNAMED_SESSION.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_attachments_line_and_code_blocks() {
        let prompt =
            "Attached files: /tmp/foo.png\nCheck this:\n```rust\nfn main() {}\n```\nplease!";
        assert_eq!(title_from_prompt(&[prompt]), "Check this: please");
    }

    #[test]
    fn empty_or_attachments_only_prompt_returns_empty() {
        assert_eq!(title_from_prompt(&[]), "");
        assert_eq!(title_from_prompt(&["   \n\t  "]), "");
        assert_eq!(
            title_from_prompt(&["Attached files: /tmp/a.png, /tmp/b.png"]),
            ""
        );
        assert_eq!(title_from_prompt(&["```js\nconst x = 1;\n```"]), "");
    }

    #[test]
    fn trims_trailing_punctuation_and_cuts_at_word_boundary() {
        assert_eq!(title_from_prompt(&["Fix login bug?!."]), "Fix login bug");

        let long = "Investigate why the websocket reconnect replay drops the final event on mobile safari browsers";
        let title = title_from_prompt(&[long]);
        assert!(title.ends_with('…'));
        assert!(title.chars().count() <= MAX_TITLE + 1);
        assert_eq!(
            title,
            "Investigate why the websocket reconnect replay drops the…"
        );

        // No space after MAX_TITLE / 2 -> hard cut at MAX_TITLE
        let no_spaces = "a".repeat(80);
        let hard = title_from_prompt(&[&no_spaces]);
        assert_eq!(hard, format!("{}…", "a".repeat(MAX_TITLE)));
    }

    #[test]
    fn sanitize_title_collapses_whitespace_and_caps_length() {
        assert_eq!(sanitize_title("  hello\n\tworld  "), "hello world");
        let long = "x".repeat(75);
        assert_eq!(sanitize_title(&long).chars().count(), MAX_TITLE);
    }

    #[test]
    fn resolve_session_title_follows_exact_precedence() {
        // 1. override wins over everything
        assert_eq!(
            resolve_session_title(SessionTitleParts {
                override_title: Some("  My custom   title "),
                kiro_title: Some("Kiro title"),
                first_prompt: Some("Prompt text"),
                folder: Some("my-repo"),
            }),
            "My custom title"
        );

        // 2. kiro title wins when override is absent or whitespace
        assert_eq!(
            resolve_session_title(SessionTitleParts {
                override_title: Some("   "),
                kiro_title: Some("Kiro title"),
                first_prompt: Some("Prompt text"),
                folder: Some("my-repo"),
            }),
            "Kiro title"
        );

        // 3. first prompt wins when override and kiro title are absent
        assert_eq!(
            resolve_session_title(SessionTitleParts {
                override_title: None,
                kiro_title: Some(""),
                first_prompt: Some("Attached files: /a\nRefactor auth."),
                folder: Some("my-repo"),
            }),
            "Refactor auth"
        );

        // 4. folder wins when prompt yields nothing
        assert_eq!(
            resolve_session_title(SessionTitleParts {
                override_title: None,
                kiro_title: None,
                first_prompt: Some("Attached files: /a"),
                folder: Some("casper"),
            }),
            "casper"
        );

        // 5. fallback to "New session"
        assert_eq!(
            resolve_session_title(SessionTitleParts::default()),
            "New session"
        );
    }
}
