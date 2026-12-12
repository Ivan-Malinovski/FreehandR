//! The title stays in the present while a step runs. Only the displayed title of a completed step changes.
//! Python's ui.past_tense has a fixed verb list shared by the terminal releases.

fn irregular(word: &str) -> Option<&'static str> {
    Some(match word {
        "being" => "was",
        "beginning" => "began",
        "breaking" => "broke",
        "bringing" => "brought",
        "building" => "built",
        "buying" => "bought",
        "catching" => "caught",
        "choosing" => "chose",
        "coming" => "came",
        "cutting" => "cut",
        "dealing" => "dealt",
        "digging" => "dug",
        "doing" => "did",
        "drawing" => "drew",
        "feeling" => "felt",
        "finding" => "found",
        "getting" => "got",
        "giving" => "gave",
        "going" => "went",
        "having" => "had",
        "hitting" => "hit",
        "holding" => "held",
        "keeping" => "kept",
        "knowing" => "knew",
        "laying" => "laid",
        "leading" => "led",
        "leaving" => "left",
        "letting" => "let",
        "losing" => "lost",
        "making" => "made",
        "meaning" => "meant",
        "meeting" => "met",
        "paying" => "paid",
        "putting" => "put",
        "reading" => "read",
        "running" => "ran",
        "saying" => "said",
        "seeing" => "saw",
        "seeking" => "sought",
        "selling" => "sold",
        "sending" => "sent",
        "setting" => "set",
        "shooting" => "shot",
        "showing" => "showed",
        "sitting" => "sat",
        "speaking" => "spoke",
        "spending" => "spent",
        "splitting" => "split",
        "standing" => "stood",
        "sticking" => "stuck",
        "taking" => "took",
        "teaching" => "taught",
        "telling" => "told",
        "thinking" => "thought",
        "understanding" => "understood",
        "winning" => "won",
        "writing" => "wrote",
        _ => return None,
    })
}

fn past(word: &str) -> Option<String> {
    let low = word.to_lowercase();
    let stem = low.strip_suffix("ing")?;
    if stem.chars().count() < 2
        || !low.chars().all(char::is_alphabetic)
        || matches!(
            low.as_str(),
            "anything"
                | "billing"
                | "ceiling"
                | "evening"
                | "everything"
                | "morning"
                | "nothing"
                | "pricing"
                | "something"
                | "spring"
                | "string"
                | "thing"
                | "things"
        )
    {
        return None;
    }
    let mut done = ["", "re", "un", "over", "out", "mis", "under"]
        .into_iter()
        .find_map(|prefix| Some(format!("{prefix}{}", irregular(low.strip_prefix(prefix)?)?)))
        .unwrap_or_else(|| {
            if let Some(base) = stem.strip_suffix('y').filter(|s| !s.ends_with(['a', 'e', 'i', 'o', 'u'])) {
                format!("{base}ied")
            } else if stem.ends_with('e') {
                format!("{stem}d")
            } else {
                format!("{stem}ed")
            }
        });
    if word.starts_with(char::is_uppercase) {
        let first = done.chars().next()?;
        done.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
    }
    Some(done)
}

pub(super) fn past_tense(title: &str) -> String {
    let mut words = title.split(' ');
    let Some(mut out) = words.next().and_then(past) else { return title.to_owned() };
    let mut joined = false;
    for word in words {
        out.push(' ');
        if let Some(done) = joined.then(|| past(word)).flatten() {
            out.push_str(&done);
        } else {
            out.push_str(word);
        }
        joined = matches!(word, "and" | "or");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_finished_leading_and_joined_verbs_change() {
        for (title, expected) in [
            ("Clarifying terminal-bench4", "Clarified terminal-bench4"),
            ("Planning the fix", "Planned the fix"),
            ("Exploring caching options", "Explored caching options"),
            ("Reading and writing files", "Read and wrote files"),
            ("Rethinking the approach", "Rethought the approach"),
            ("Playing it safe", "Played it safe"),
            ("Agreeing on names", "Agreed on names"),
            ("Pricing details", "Pricing details"),
            ("Next steps", "Next steps"),
            ("Running  or undoing tests", "Ran  or undid tests"),
        ] {
            assert_eq!(past_tense(title), expected);
        }
    }
}
