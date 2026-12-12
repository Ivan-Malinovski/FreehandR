//! Translate syntax scopes to Freehand's terminal roles. Keep the original bytes in every run so
//! highlighting never affects line wrapping or a copy from the log.
use crate::rich::{seg, Line};
use std::sync::LazyLock;
use two_face::re_exports::syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

// A scope can be nested inside a more important one, e.g. punctuation inside a string.
// Earlier entries take precedence. Keep color names out of the parser so theme changes redraw old replies.
static ROLES: LazyLock<Vec<(Scope, &str)>> = LazyLock::new(|| {
    [
        ("markup.inserted", "syntax.add"),
        ("markup.deleted", "syntax.del"),
        ("meta.diff.header.from-file", "syntax.del"),
        ("meta.diff.header.to-file", "syntax.add"),
        ("meta.diff.range", "accent"),
        ("comment", "italic dim"),
        ("meta.mapping.key.json", "accent"),
        ("meta.group.expansion.parameter.shell", ""),
        ("entity.name.tag.toml", ""),
        ("entity.name.tag", "accent"),
        ("entity.other.attribute-name", "code"),
        ("string.unquoted.plain", ""),
        ("string", "syntax.str"),
        ("storage.type.string", "syntax.str"),
        ("source.yaml", ""),
        ("constant.numeric", "syntax.num"),
        ("constant.language", "syntax.num"),
        ("support.macro", "code"),
        ("meta.annotation.python", "code"),
        ("entity.name.class", "code"),
        ("entity.name.function.js", ""),
        ("entity.name.function.go", ""),
        ("entity.name.function", "code"),
        ("keyword.operator.logical.python", "accent"),
        ("keyword.operator", ""),
        ("keyword", "accent"),
        ("storage", "accent"),
        ("support.type.primitive", "accent"),
        ("invalid.illegal", "err"),
    ]
    .into_iter()
    .map(|(prefix, role)| (Scope::new(prefix).unwrap(), role))
    .collect()
});

fn role(stack: &ScopeStack, text: &str) -> &'static str {
    if matches!(text.trim(), "self" | "cls") && stack.scopes.iter().any(|s| PARAM.is_prefix_of(*s)) {
        return "italic";
    }
    ROLES
        .iter()
        .find_map(|(prefix, style)| stack.scopes.iter().any(|s| prefix.is_prefix_of(*s)).then_some(*style))
        .unwrap_or("")
}

static PARAM: LazyLock<Scope> = LazyLock::new(|| Scope::new("variable.parameter").unwrap());

fn append(out: &mut Line, stack: &ScopeStack, text: &str) {
    if text.is_empty() {
        return;
    }
    let style = role(stack, text);
    match out.last_mut() {
        Some(last) if last.style == style => last.text.push_str(text),
        _ => out.push(seg(text, style)),
    }
}

pub(super) fn highlight(lang: &str, code: &str) -> Option<Line> {
    // Generated data and minified files must stay readable without spending a turn parsing a single line.
    if code.len() > 128 * 1024 || code.lines().any(|s| s.len() > 4096) {
        return None;
    }
    let token = match lang {
        "shell" | "zsh" => "sh",
        "python3" => "py",
        "patch" => "diff",
        other => other,
    };
    let syntax = SYNTAXES.find_syntax_by_token(token)?;
    let mut parser = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut out = vec![];
    for line in code.split_inclusive('\n') {
        let mut start = 0;
        for (at, op) in parser.parse_line(line, &SYNTAXES).ok()? {
            append(&mut out, &stack, line.get(start..at)?);
            stack.apply(&op).ok()?;
            // Every span scans the active scopes. Avoid quadratic work on deeply nested generated code.
            if stack.len() > 96 {
                return None;
            }
            start = at;
        }
        append(&mut out, &stack, line.get(start..)?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich::plain;

    #[test]
    fn syntax_state_survives_multiline_comments_and_incomplete_code() {
        let code = "/* first\n\t第二行 */\nlet s = \"🍐";
        let runs = highlight("rs", code).unwrap();
        assert_eq!(plain(&runs), code);
        assert_eq!(runs[0].text, "/* first\n\t第二行 */");
        assert_eq!(runs[0].style, "italic dim");
        assert_eq!(runs.last().unwrap().style, "syntax.str");
    }

    #[test]
    fn common_fence_aliases_use_the_same_styles() {
        for (lang, alias, code) in [
            ("python", "python3", "return 2"),
            ("bash", "shell", "# title\necho 'message'"),
            ("diff", "patch", "-old\n+new"),
        ] {
            let expected = highlight(lang, code).unwrap();
            assert!(expected.iter().any(|s| !s.style.is_empty()));
            assert_eq!(highlight(alias, code).unwrap(), expected);
        }
    }

    #[test]
    fn unknown_and_oversized_code_fall_back_to_plain_text() {
        assert!(highlight("no-such-language", "fn main() {}").is_none());
        assert!(highlight("js", &"x".repeat(4097)).is_none());
        assert!(highlight("rs", &"x\n".repeat(65537)).is_none());
        assert!(highlight("json", &"[".repeat(200)).is_none());
    }
}
