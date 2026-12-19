//! Removes credentials from tool output before it is shown or sent to a model.

const TOKEN_PREFIXES: [&str; 10] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "xoxb-",
    "xoxp-",
    "glpat-",
];

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '=')
}

/// Replaces known token shapes and `Bearer …` / `token …` values with `[redacted]`.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while !rest.is_empty() {
        for prefix in TOKEN_PREFIXES {
            if rest.starts_with(prefix) && word_boundary(text, rest) {
                let len = rest.find(|c: char| !is_token_char(c)).unwrap_or(rest.len());
                if len >= prefix.len() + 8 {
                    out.push_str("[redacted]");
                    rest = &rest[len..];
                    continue 'outer;
                }
            }
        }
        for scheme in ["Bearer ", "bearer ", "token "] {
            if rest.starts_with(scheme) && word_boundary(text, rest) {
                let value = &rest[scheme.len()..];
                let len = value
                    .find(|c: char| !is_token_char(c))
                    .unwrap_or(value.len());
                if len >= 16 {
                    out.push_str(scheme);
                    out.push_str("[redacted]");
                    rest = &value[len..];
                    continue 'outer;
                }
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

fn word_boundary(full: &str, rest: &str) -> bool {
    let offset = full.len() - rest.len();
    full[..offset]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_and_bearer_values() {
        assert_eq!(
            redact("token: ghp_abcdefghijklmnop1234 ok"),
            "token: [redacted] ok"
        );
        assert_eq!(
            redact("Authorization: Bearer abcdefghijklmnopqrstuvwx"),
            "Authorization: Bearer [redacted]"
        );
        assert_eq!(redact("my-sk-thing is fine"), "my-sk-thing is fine");
        assert_eq!(redact("ñandú ghs_1234567890abcdef"), "ñandú [redacted]");
    }
}
