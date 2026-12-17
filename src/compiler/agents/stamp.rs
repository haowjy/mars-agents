//! Managed-file stamp for target agent files Mars writes.
//!
//! Every native agent file Mars writes into a target directory carries one comment line that the
//! harness's parser ignores:
//! - Markdown with YAML frontmatter (`.claude`, `.opencode`, `.pi`, `.agy`, generic targets):
//!   `# managed by mars` as the first line inside `---\n...\n---`.
//! - TOML (`.codex`): `# managed by mars` on line 1.
//!
//! Only an unstamped target file (with no lock record) is adopted in place as the project's own.
//! A stamped file is Mars's even when `mars.lock` or `.mars/machine.lock` is missing.

pub(crate) const MANAGED_STAMP: &str = "# managed by mars";

/// Insert [`MANAGED_STAMP`] inside a Markdown file's YAML frontmatter (or wrap a minimal
/// frontmatter block when the file has none). Idempotent.
pub(crate) fn apply_markdown(bytes: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return bytes.to_vec();
    };
    if has_markdown_stamp(text) {
        return bytes.to_vec();
    }
    let (bom, rest) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    if let Some(after_open) = rest.strip_prefix("---\r\n") {
        format!("{bom}---\r\n{MANAGED_STAMP}\r\n{after_open}").into_bytes()
    } else if let Some(after_open) = rest.strip_prefix("---\n") {
        format!("{bom}---\n{MANAGED_STAMP}\n{after_open}").into_bytes()
    } else {
        format!("{bom}---\n{MANAGED_STAMP}\n---\n{rest}").into_bytes()
    }
}

/// Prepend [`MANAGED_STAMP`] as line 1 of a TOML file. Idempotent.
pub(crate) fn apply_toml(bytes: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return bytes.to_vec();
    };
    if has_toml_stamp(text) {
        return bytes.to_vec();
    }
    let (bom, rest) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    format!("{bom}{MANAGED_STAMP}\n{rest}").into_bytes()
}

/// Whether `text` has [`MANAGED_STAMP`] as a comment line inside its YAML frontmatter.
pub(crate) fn has_markdown_stamp(text: &str) -> bool {
    let rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(after_open) = rest
        .strip_prefix("---\r\n")
        .or_else(|| rest.strip_prefix("---\n"))
    else {
        return false;
    };
    for line in after_open.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line == "---" || line == "..." {
            return false;
        }
        if line.trim() == MANAGED_STAMP {
            return true;
        }
    }
    false
}

/// Whether `text` has [`MANAGED_STAMP`] among its leading comment lines (before any key or table,
/// so text inside a multiline string cannot match).
pub(crate) fn has_toml_stamp(text: &str) -> bool {
    let rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in rest.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == MANAGED_STAMP {
            return true;
        }
        if !trimmed.starts_with('#') {
            return false;
        }
    }
    false
}

/// Whether `bytes` carries Mars's managed-file stamp for its format.
pub(crate) fn has_stamp(bytes: &[u8], is_toml: bool) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    if is_toml {
        has_toml_stamp(text)
    } else {
        has_markdown_stamp(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_stamp_inserts_inside_frontmatter_and_is_idempotent() {
        let raw = b"---\nname: explorer\n---\n# Explorer\n";
        let stamped = apply_markdown(raw);
        let text = std::str::from_utf8(&stamped).unwrap();
        assert_eq!(
            text,
            "---\n# managed by mars\nname: explorer\n---\n# Explorer\n"
        );
        assert!(has_stamp(&stamped, false));
        assert_eq!(apply_markdown(&stamped), stamped);
    }

    #[test]
    fn markdown_stamp_handles_crlf_bom_and_no_frontmatter() {
        let crlf = b"\xef\xbb\xbf---\r\nname: a\r\n---\r\nbody\r\n";
        let stamped = apply_markdown(crlf);
        assert!(has_stamp(&stamped, false));
        assert!(
            std::str::from_utf8(&stamped)
                .unwrap()
                .starts_with("\u{feff}---\r\n# managed by mars\r\nname: a")
        );

        let bare = b"# Bare agent\n";
        let stamped_bare = apply_markdown(bare);
        assert_eq!(
            std::str::from_utf8(&stamped_bare).unwrap(),
            "---\n# managed by mars\n---\n# Bare agent\n"
        );
        assert!(has_stamp(&stamped_bare, false));
    }

    #[test]
    fn markdown_stamp_ignores_comment_in_body() {
        let user = b"---\nname: explorer\n---\n# managed by mars\n";
        assert!(!has_stamp(user, false));
    }

    #[test]
    fn toml_stamp_prepends_comment_and_ignores_multiline_strings() {
        let raw =
            b"name = \"explorer\"\ndeveloper_instructions = \"\"\"\n# managed by mars\n\"\"\"\n";
        assert!(!has_stamp(raw, true));
        let stamped = apply_toml(raw);
        let text = std::str::from_utf8(&stamped).unwrap();
        assert!(text.starts_with("# managed by mars\nname = \"explorer\""));
        assert!(has_stamp(&stamped, true));
        assert_eq!(apply_toml(&stamped), stamped);
    }
}
