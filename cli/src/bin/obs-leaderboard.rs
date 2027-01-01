//! obs-leaderboard — high-value commit leaderboard (value, not volume; spam scores 0).
//! Usage: obs-leaderboard            # print markdown table
//!        obs-leaderboard --write    # update the block in docs/LEADERBOARD.md and README.md
use obs_rust_cli::truncate_chars;
use std::collections::BTreeMap;
use std::process::Command;

const SPAM: &[&str] = &[
    "typo",
    "whitespace",
    "wip",
    "merge",
    "revert",
    "bump",
    "format",
    "lint",
    "cosmetic",
];
const RULES: &[(&[&str], u32, &str)] = &[
    (&["fix", "perf", "security"], 4, "fix"),
    (&["feat", "feature", "add", "new"], 4, "feat"),
    (&["theme", "ui", "ux"], 3, "theme"),
    (
        &[
            "slice", "encoder", "profile", "vaapi", "pipewire", "audio", "pad", "steer", "tune",
        ],
        3,
        "tune",
    ),
    (
        &["docs", "doc", "notes", "roadmap", "audit", "agents"],
        2,
        "docs",
    ),
    (&["test", "probe"], 2, "test"),
];

const START: &str = "<!-- LEADERBOARD:START -->";
const END: &str = "<!-- LEADERBOARD:END -->";
const TARGETS: [&str; 2] = ["docs/LEADERBOARD.md", "README.md"];
/// Maximum highlight length in Unicode scalar values (never splits a UTF-8 char).
const HIGHLIGHT_MAX_CHARS: usize = 220;

fn has_word(sub: &str, w: &str) -> bool {
    sub.split(|c: char| !c.is_alphanumeric())
        .any(|t| t.eq_ignore_ascii_case(w))
}

fn weight(subject: &str) -> u32 {
    let lo = subject.to_lowercase();
    let tokens: Vec<&str> = lo
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if SPAM.iter().any(|s| tokens.iter().any(|t| t == s)) {
        return 0;
    }
    for (words, w, _) in RULES {
        if words
            .iter()
            .any(|w0| tokens.iter().any(|t| t == w0) || has_word(&lo, w0))
        {
            return *w;
        }
    }
    1
}

/// Replace the `<!-- LEADERBOARD:START -->…<!-- LEADERBOARD:END -->` block in
/// `content`; `None` when either marker is missing or out of order.
fn replace_block(content: &str, block: &str) -> Option<String> {
    let start = content.find(START)?;
    let end = content.find(END)?;
    if end < start + START.len() {
        return None;
    }
    Some(format!(
        "{}{}{}",
        &content[..start],
        block,
        &content[end + END.len()..]
    ))
}

fn write_target(root: &str, rel: &str, block: &str) -> Result<(), String> {
    let path = format!("{root}/{rel}");
    let content = std::fs::read_to_string(&path).map_err(|e| format!("{rel}: {e}"))?;
    match replace_block(&content, block) {
        Some(out) => {
            std::fs::write(&path, out).map_err(|e| format!("{rel}: write: {e}"))?;
            println!("updated {path}");
            Ok(())
        }
        None => Err(format!("{rel}: no LEADERBOARD markers, skipped")),
    }
}

fn main() {
    let root = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let log = Command::new("git")
        .args(["-C", &root, "log", "--pretty=format:%an|%ae|%s"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    struct Row {
        score: u32,
        count: u32,
        best: Vec<(u32, String)>,
    }
    let mut map: BTreeMap<String, Row> = BTreeMap::new();
    for line in log.lines() {
        let mut parts = line.splitn(3, '|');
        let (name, email, subject) = match (parts.next(), parts.next(), parts.next()) {
            (Some(a), Some(b), Some(c)) => (a, b, c),
            _ => continue,
        };
        let w = weight(subject);
        if w == 0 {
            continue;
        }
        let key = format!("{name} <{email}>");
        let r = map.entry(key).or_insert(Row {
            score: 0,
            count: 0,
            best: Vec::new(),
        });
        r.score += w;
        r.count += 1;
        r.best.push((w, subject.to_string()));
    }
    let mut ranked: Vec<(String, Row)> = map.into_iter().collect();
    ranked.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(&b.0)));
    let mut table = String::from(
        "| # | Contributor | Value score | Valued commits | Highlights |\n|---|---|---|---|---|\n",
    );
    for (i, (who, mut r)) in ranked.into_iter().enumerate() {
        r.best.sort_by_key(|a| std::cmp::Reverse(a.0));
        let hl: Vec<String> = r
            .best
            .iter()
            .take(3)
            .map(|(_, s)| s.replace('|', "/"))
            .collect();
        let h = truncate_chars(&hl.join("; "), HIGHLIGHT_MAX_CHARS);
        table.push_str(&format!(
            "| {} | `{who}` | **{}** | {} | {} |\n",
            i + 1,
            r.score,
            r.count,
            h
        ));
    }
    if std::env::args().any(|a| a == "--write") {
        let stamp = Command::new("date")
            .arg("+%Y-%m-%d %H:%M")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let block =
            format!("{START}\n_Updated {stamp} by `obs-leaderboard --write`_\n\n{table}{END}");
        let mut updated = 0;
        for rel in TARGETS {
            match write_target(&root, rel, &block) {
                Ok(()) => updated += 1,
                Err(e) => eprintln!("obs-leaderboard: {e}"),
            }
        }
        if updated == 0 {
            eprintln!("obs-leaderboard: no leaderboard block updated");
            std::process::exit(1);
        }
    } else {
        print!("{table}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_block_swaps_only_the_marked_region() {
        let doc = "intro\n<!-- LEADERBOARD:START -->\nold table\n<!-- LEADERBOARD:END -->\noutro\n";
        let out = replace_block(
            doc,
            "<!-- LEADERBOARD:START -->\nnew\n<!-- LEADERBOARD:END -->",
        )
        .expect("markers present");
        assert_eq!(
            out,
            "intro\n<!-- LEADERBOARD:START -->\nnew\n<!-- LEADERBOARD:END -->\noutro\n"
        );
        assert!(!out.contains("old table"));
        assert!(out.starts_with("intro\n"));
        assert!(out.ends_with("outro\n"));
    }

    #[test]
    fn replace_block_handles_empty_marked_region() {
        let doc = "a\n<!-- LEADERBOARD:START --><!-- LEADERBOARD:END -->\nb\n";
        let out = replace_block(doc, "X").expect("markers present");
        assert_eq!(out, "a\nX\nb\n");
    }

    #[test]
    fn replace_block_returns_none_without_markers() {
        assert_eq!(replace_block("# no markers here\n", "X"), None);
        assert_eq!(
            replace_block("<!-- LEADERBOARD:START -->\nonly start\n", "X"),
            None
        );
        assert_eq!(
            replace_block(
                "<!-- LEADERBOARD:END -->\n<!-- LEADERBOARD:START -->\n",
                "X"
            ),
            None
        );
    }

    #[test]
    fn highlights_are_char_safe_and_bounded() {
        let long = "é".repeat(500);
        let h = truncate_chars(&long, HIGHLIGHT_MAX_CHARS);
        assert_eq!(h.chars().count(), HIGHLIGHT_MAX_CHARS);
        assert_eq!(h.len(), HIGHLIGHT_MAX_CHARS * 2);
        let short = truncate_chars("fix: obs-zoom", HIGHLIGHT_MAX_CHARS);
        assert_eq!(short, "fix: obs-zoom");
    }

    #[test]
    fn weight_rules() {
        assert_eq!(weight("fix(cli): obs-zoom reads user.ini"), 4);
        assert_eq!(weight("docs: typo fix"), 0);
        assert_eq!(weight("feat: rust launcher"), 4);
        assert_eq!(weight("chore: something vague"), 1);
    }
}
