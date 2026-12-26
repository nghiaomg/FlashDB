//! Parameter placeholders and destructive-statement detection, ported from
//! `src/lib/queryGuard.ts`. Comments and string literals are never scanned.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Word,
    Literal,
    Quoted,
    Comment,
    Punct,
    Space,
}

pub(crate) fn tokenize(sql: &str) -> Vec<(Kind, &str)> {
    let mut tokens = Vec::new();
    let mut chars = sql.char_indices().peekable();
    while let Some((start, first)) = chars.next() {
        let kind = match first {
            '\'' | '"' | '`' => {
                while let Some((_, next)) = chars.next() {
                    // A doubled quote is an escaped quote, not the end.
                    if next == first && chars.next_if(|(_, c)| *c == first).is_none() {
                        break;
                    }
                }
                if first == '\'' {
                    Kind::Literal
                } else {
                    Kind::Quoted
                }
            }
            '-' if chars.peek().is_some_and(|(_, c)| *c == '-') => {
                while chars.next_if(|(_, c)| *c != '\n').is_some() {}
                Kind::Comment
            }
            '/' if chars.next_if(|(_, c)| *c == '*').is_some() => {
                let mut previous = ' ';
                for (_, next) in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
                Kind::Comment
            }
            c if c.is_whitespace() => {
                while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
                Kind::Space
            }
            c if is_word(c) => {
                while chars.next_if(|(_, c)| is_word(*c)).is_some() {}
                Kind::Word
            }
            _ => Kind::Punct,
        };
        let end = chars.peek().map_or(sql.len(), |(index, _)| *index);
        tokens.push((kind, &sql[start..end]));
    }
    tokens
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// A `:name` or `{{name}}` placeholder covering `tokens[start..end]`.
struct Placeholder<'a> {
    start: usize,
    end: usize,
    name: &'a str,
}

fn placeholders<'a>(tokens: &[(Kind, &'a str)]) -> Vec<Placeholder<'a>> {
    let text = |index: usize| tokens.get(index).map(|(_, text)| *text);
    let name = |index: usize| {
        tokens
            .get(index)
            .filter(|(kind, text)| {
                *kind == Kind::Word && !text.starts_with(|c: char| c.is_ascii_digit())
            })
            .map(|(_, text)| *text)
    };
    let skip_space = |index: usize| match tokens.get(index) {
        Some((Kind::Space, _)) => index + 1,
        _ => index,
    };
    let mut found = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        // `::` is PostgreSQL's cast operator.
        if text(index) == Some(":") && text(index + 1) == Some(":") {
            index += 2;
            continue;
        }
        if text(index) == Some(":") {
            if let Some(name) = name(index + 1) {
                found.push(Placeholder {
                    start: index,
                    end: index + 2,
                    name,
                });
                index += 2;
                continue;
            }
        }
        if text(index) == Some("{") && text(index + 1) == Some("{") {
            let at = skip_space(index + 2);
            let close = skip_space(at + 1);
            if let Some(name) = name(at) {
                if text(close) == Some("}") && text(close + 1) == Some("}") {
                    found.push(Placeholder {
                        start: index,
                        end: close + 2,
                        name,
                    });
                    index = close + 2;
                    continue;
                }
            }
        }
        index += 1;
    }
    found
}

/// Placeholder names in first-seen order, without duplicates.
pub fn extract_params(sql: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for placeholder in placeholders(&tokenize(sql)) {
        if !names.iter().any(|name| name == placeholder.name) {
            names.push(placeholder.name.to_string());
        }
    }
    names
}

/// Replaces each placeholder with its value as a quoted string literal.
/// `backslash_escapes` is for MySQL, where `\` escapes inside literals.
pub fn bind_params(sql: &str, values: &[(String, String)], backslash_escapes: bool) -> String {
    let tokens = tokenize(sql);
    let mut out = String::new();
    let mut next = 0;
    for placeholder in placeholders(&tokens) {
        let Some((_, value)) = values.iter().find(|(name, _)| name == placeholder.name) else {
            continue;
        };
        out.extend(
            tokens[next..placeholder.start]
                .iter()
                .map(|(_, text)| *text),
        );
        let mut value = value.clone();
        if backslash_escapes {
            value = value.replace('\\', "\\\\");
        }
        out.push('\'');
        out.push_str(&value.replace('\'', "''"));
        out.push('\'');
        next = placeholder.end;
    }
    out.extend(tokens[next..].iter().map(|(_, text)| *text));
    out
}

/// Why a script should be confirmed before it runs; empty when it is harmless.
pub fn risks(sql: &str) -> Vec<&'static str> {
    let words: Vec<String> = tokenize(sql)
        .into_iter()
        .filter(|(kind, _)| matches!(kind, Kind::Word | Kind::Punct))
        .map(|(_, text)| text.to_ascii_uppercase())
        .collect();
    let has = |word: &str| words.iter().any(|item| item == word);
    let mut reasons = Vec::new();
    if has("DROP") {
        reasons.push("drop");
    }
    if has("TRUNCATE") {
        reasons.push("truncate");
    }
    if has("FLUSHALL") || has("FLUSHDB") {
        reasons.push("flush");
    }
    // Each statement needs its own WHERE, so look no further than the next `;`.
    for statement in words.split(|word| word == ";") {
        for (verb, reason) in [("DELETE", "deleteAll"), ("UPDATE", "updateAll")] {
            if let Some(at) = statement.iter().position(|word| word == verb) {
                // `ON DELETE`, `FOR UPDATE` and `ON UPDATE` are clauses, not statements.
                let clause = at > 0 && matches!(statement[at - 1].as_str(), "ON" | "FOR");
                if !clause
                    && !statement[at..].iter().any(|word| word == "WHERE")
                    && !reasons.contains(&reason)
                {
                    reasons.push(reason);
                }
            }
        }
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_placeholders_outside_literals_comments_and_casts() {
        let sql = "select :id::int, {{ name }}, ':no', '{{no}}' -- :no\n/* :no */ where a = :id";
        assert_eq!(extract_params(sql), ["id", "name"]);
        assert!(extract_params("select a[1:2], '10:30'").is_empty());
    }

    #[test]
    fn binds_values_as_escaped_literals() {
        let values = vec![("v".to_string(), r"O'Hara\".to_string())];
        assert_eq!(
            bind_params("select :v, ':v', {{v}}", &values, false),
            r"select 'O''Hara\', ':v', 'O''Hara\'"
        );
        assert_eq!(
            bind_params("select :v", &values, true),
            r"select 'O''Hara\\'"
        );
    }

    #[test]
    fn flags_destructive_statements_only() {
        assert!(risks("select 'drop table x' -- delete from y").is_empty());
        assert!(risks("delete from t where id = 1").is_empty());
        assert!(risks("select * from t for update").is_empty());
        assert_eq!(risks("DROP TABLE t"), ["drop"]);
        assert_eq!(risks("delete from t"), ["deleteAll"]);
        assert_eq!(
            risks("update t set a = 1; select 1 where true"),
            ["updateAll"]
        );
        assert_eq!(risks("truncate t"), ["truncate"]);
    }
}
