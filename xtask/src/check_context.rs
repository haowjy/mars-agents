//! Links, headings and conflict markers in tracked Markdown, and what `AGENTS.md` and `.context/`
//! still name after the branch removed it.

use crate::repo::{self, Log, dirname, git, git_paths, join, line_of};
use crate::rust_symbols::{code_words, definable_names, extract_symbols, words};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

fn read(root: &Path, file: &str) -> Result<String, String> {
    Ok(repo::read(root, file)?.replace("\r\n", "\n"))
}

/// Package inputs for tests, and folders a sync writes: their Markdown isn't about this repo.
fn is_excluded(file: &str) -> bool {
    dirname(file).split('/').any(|dir| {
        matches!(
            dir,
            "fixtures" | "vendor" | ".claude" | ".codex" | ".opencode" | ".pi" | ".agy" | ".mars"
        )
    })
}

fn is_guide(file: &str) -> bool {
    file.ends_with(".md")
        && (file.split('/').any(|part| part == ".context")
            || file.rsplit('/').next() == Some("AGENTS.md"))
}

fn is_source(file: &str) -> bool {
    let extension = file.rsplit_once('.').map_or("", |(_, extension)| extension);
    matches!(
        extension,
        "rs" | "js"
            | "cjs"
            | "mjs"
            | "ts"
            | "cts"
            | "mts"
            | "py"
            | "sh"
            | "ps1"
            | "toml"
            | "yaml"
            | "yml"
    ) && !is_excluded(file)
}

/// `text` with every character but newlines blanked in `ranges`, so offsets stay.
fn blank(text: &str, ranges: impl IntoIterator<Item = Range<usize>>) -> String {
    let mut out = String::with_capacity(text.len());
    for range in ranges {
        out.push_str(&text[out.len()..range.start]);
        out.extend(
            text[range]
                .bytes()
                .map(|b| if b == b'\n' { '\n' } else { ' ' }),
        );
    }
    out.push_str(&text[out.len()..]);
    out
}

fn skip_space(text: &str, at: usize) -> usize {
    text.len() - text[at..].trim_start().len()
}

/// The end of the line `at` is on.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |len| at + len)
}

fn run_len(text: &str, at: usize, c: char) -> usize {
    text[at..].len() - text[at..].trim_start_matches(c).len()
}

/// Where the code span that opens with `ticks` backticks before `at` closes: the next run of as
/// many on the same line.
fn closing_ticks(text: &str, mut at: usize, ticks: usize) -> Option<usize> {
    let end = line_end(text, at);
    loop {
        at += text[at..end].find('`')?;
        let run = run_len(text, at, '`');
        if run == ticks {
            return Some(at);
        }
        at += run;
    }
}

struct CodeSpan {
    /// With its backticks.
    range: Range<usize>,
    content: Range<usize>,
}

fn code_spans(text: &str) -> Vec<CodeSpan> {
    let mut spans = Vec::new();
    let mut at = 0;
    while let Some(found) = text[at..].find('`') {
        let start = at + found;
        let ticks = run_len(text, start, '`');
        at = start + ticks;
        if text[..start].ends_with('\\') {
            continue;
        }
        if let Some(close) = closing_ticks(text, at, ticks) {
            let content = at..close;
            at = close + ticks;
            let range = start..at;
            spans.push(CodeSpan { range, content });
        }
    }
    spans
}

/// A link or link definition: where it is, and the destination it names.
struct Link<'a> {
    range: Range<usize>,
    label: Range<usize>,
    value: &'a str,
}

/// `[label](destination "title")`.
fn links(text: &str) -> Vec<Link<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('[').map(|len| at + len) {
        let escaped = text[..open].ends_with('\\');
        match link_at(text, open).filter(|_| !escaped) {
            Some(link) => {
                at = link.range.end;
                found.push(link);
            }
            None => at = open + 1,
        }
    }
    found
}

fn link_at(text: &str, open: usize) -> Option<Link<'_>> {
    let label = open + 1..open + text[open..].find(']')?;
    if !text[label.end..].starts_with("](") {
        return None;
    }
    let start = skip_space(text, label.end + 2);
    let link = |value: Range<usize>, end: usize| Link {
        range: open..end,
        label: label.clone(),
        value: &text[value],
    };
    if text[start..].starts_with('<') {
        let line = &text[start..line_end(text, start)];
        for (at, _) in line.match_indices('>') {
            let close = start + at;
            if let Some(end) = link_close(text, close + 1) {
                return Some(link(start + 1..close, end));
            }
        }
    }
    let mut end = start;
    while let Some(c) = text[end..].chars().next() {
        if c == '(' {
            // One level of parentheses may stand in a destination.
            let is_edge = |c: char| c.is_whitespace() || c == '(' || c == ')';
            match text[end + 1..].find(is_edge).map(|len| end + 1 + len) {
                Some(close) if text[close..].starts_with(')') => end = close + 1,
                _ => break,
            }
        } else if c == ')' || c.is_whitespace() {
            break;
        } else {
            end += c.len_utf8();
        }
    }
    if end == start {
        return None;
    }
    Some(link(start..end, link_close(text, end)?))
}

/// Past the optional title and `)` that end a link whose destination ends at `at`.
fn link_close(text: &str, at: usize) -> Option<usize> {
    let mut end = skip_space(text, at);
    if end > at
        && let Some(quote) = text[end..]
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))
    {
        let title = end + 1;
        end = skip_space(text, title + text[title..].find(quote)? + 1);
    }
    text[end..].starts_with(')').then_some(end + 1)
}

/// `[label]: destination` at the start of a line.
fn definitions(text: &str) -> Vec<Link<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let next_line = |at| (line_end(text, at) + 1).min(text.len());
        match definition_at(text, at) {
            Some(link) => {
                at = next_line(link.range.end);
                found.push(link);
            }
            None => at = next_line(at),
        }
    }
    found
}

fn definition_at(text: &str, line: usize) -> Option<Link<'_>> {
    let open = line + run_len(text, line, ' ');
    if open > line + 3 || !text[open..].starts_with('[') {
        return None;
    }
    let label = open + 1..open + 1 + text[open + 1..].find([']', '\n'])?;
    if label.is_empty() || !text[label.end..].starts_with("]:") {
        return None;
    }
    let start = skip_space(text, label.end + 2);
    let in_angles = text[start..line_end(text, start)]
        .strip_prefix('<')
        .and_then(|rest| rest.find('>'));
    let (value, end) = match in_angles {
        Some(len) => (start + 1..start + 1 + len, start + len + 2),
        None => {
            let rest = &text[start..];
            let end = start + rest.find(char::is_whitespace).unwrap_or(rest.len());
            (start..end, end)
        }
    };
    (end > start).then(|| Link {
        range: line..end,
        label,
        value: &text[value],
    })
}

/// `text` with fenced code and HTML comments blanked, line numbers kept.
fn prose(text: &str) -> String {
    let mut fence: Option<&str> = None;
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let marker = fence_marker(line);
        match (fence, marker) {
            (Some(open), Some((ticks, info)))
                if ticks.starts_with(open) && info.trim().is_empty() =>
            {
                fence = None;
                lines.push("");
            }
            (Some(_), _) => lines.push(""),
            (None, Some((ticks, info))) if !(ticks.starts_with('`') && info.contains('`')) => {
                fence = Some(ticks);
                lines.push("");
            }
            (None, _) => lines.push(line),
        }
    }
    let text = lines.join("\n");
    let mut comments = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find("<!--").map(|len| at + len) {
        let Some(len) = text[start + 4..].find("-->") else {
            break;
        };
        at = start + 4 + len + 3;
        comments.push(start..at);
    }
    blank(&text, comments)
}

/// The backticks or tildes that open or close a fence on `line`, and what follows them.
fn fence_marker(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start_matches(|c: char| c == '>' || c.is_whitespace());
    let ticks = run_len(line, 0, '`').max(run_len(line, 0, '~'));
    (ticks >= 3).then(|| line.split_at(ticks))
}

/// Where a local link on a page leads.
struct LocalLink<'a> {
    index: usize,
    value: &'a str,
    /// The file and the heading, or `None` when the link's `%` escapes are broken.
    target: Option<(String, Option<String>)>,
}

/// Local links on the page `file`. `body` is its prose with code spans blanked.
fn local_links<'a>(file: &str, body: &'a str) -> Vec<LocalLink<'a>> {
    let definitions = definitions(body);
    let rest = blank(body, definitions.iter().map(|link| link.range.clone()));
    let inline = links(&rest).into_iter().map(|link| {
        // `rest` is as long as `body`, and a destination it holds is not blanked.
        let start = link.value.as_ptr() as usize - rest.as_ptr() as usize;
        (link.range.start, &body[start..start + link.value.len()])
    });
    let found = definitions
        .iter()
        .map(|link| (link.range.start, link.value))
        .chain(inline);
    found
        .filter(|(_, value)| !is_url(value))
        .map(|(index, value)| LocalLink {
            index,
            value,
            target: link_target(file, value),
        })
        .collect()
}

/// Whether `value` starts with a scheme or `//`.
fn is_url(value: &str) -> bool {
    value.starts_with("//")
        || value.split_once(':').is_some_and(|(scheme, _)| {
            scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        })
}

fn link_target(file: &str, value: &str) -> Option<(String, Option<String>)> {
    let mut parts = value.split('#');
    let name = parts.next().unwrap_or_default();
    let path = decode_uri(name.split('?').next().unwrap_or_default())?;
    let fragment = match parts.next() {
        Some(fragment) => Some(decode_uri(fragment)?).filter(|fragment| !fragment.is_empty()),
        None => None,
    };
    let target = if path.is_empty() {
        file.to_owned()
    } else if path.starts_with('/') {
        join(".", &path)
    } else {
        join(dirname(file), &path)
    };
    Some((target, fragment))
}

/// `text` with its `%XX` escapes decoded, or `None` when they aren't valid UTF-8.
fn decode_uri(text: &str) -> Option<String> {
    let mut parts = text.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        let digits = part.get(..2)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
        bytes.extend(&part.as_bytes()[2..]);
    }
    String::from_utf8(bytes).ok()
}

/// Heading anchors as GitHub makes them, and explicit HTML ids.
fn anchor_ids(text: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        let heading = match atx_heading(line) {
            Some(heading) => heading,
            None if is_setext_text(line) && lines.peek().is_some_and(|next| is_underline(next)) => {
                lines.next();
                line
            }
            None => continue,
        };
        let base = anchor(heading);
        let mut id = base.clone();
        let mut n = 1;
        while !ids.insert(id) {
            id = format!("{base}-{n}");
            n += 1;
        }
    }
    ids.extend(html_ids(text));
    ids
}

/// The text of `## text`.
fn atx_heading(line: &str) -> Option<&str> {
    let indent = run_len(line, 0, ' ');
    let level = run_len(line, indent, '#');
    let text = &line[indent + level..];
    let is_heading = indent <= 3 && (1..=6).contains(&level) && text.starts_with(' ');
    Some(text.trim_start_matches(' ')).filter(|text| is_heading && !text.is_empty())
}

fn is_setext_text(line: &str) -> bool {
    line.starts_with(|c: char| c != '#' && !c.is_whitespace())
}

/// The `===` or `---` under a heading's text.
fn is_underline(line: &str) -> bool {
    let indent = run_len(line, 0, ' ');
    let line = line[indent..].trim_end_matches(' ');
    let is_all = |c| !line.is_empty() && run_len(line, 0, c) == line.len();
    indent <= 3 && (is_all('=') || is_all('-'))
}

fn anchor(heading: &str) -> String {
    let mut text = String::new();
    let mut at = 0;
    for link in links(heading) {
        text.push_str(&heading[at..link.range.start]);
        text.push_str(&heading[link.label]);
        at = link.range.end;
    }
    text.push_str(&heading[at..]);

    let text = without_tags(&text);
    let mut text = text.as_str();
    // Closing hashes: `## text ##`.
    let unclosed = text.trim_end_matches(' ').trim_end_matches('#');
    if unclosed.ends_with(' ') {
        text = unclosed;
    }
    text.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '_' | '-'))
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect()
}

/// `text` without HTML tags. `<name>` in a code span is text; elsewhere it is a tag.
fn without_tags(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(['`', '<']).map(|len| at + len) {
        out.push_str(&text[at..start]);
        at = start;
        if text[start..].starts_with('<') {
            match text[start..].find('>') {
                Some(len) if len > 1 => at = start + len + 1,
                _ => {
                    out.push('<');
                    at += 1;
                }
            }
            continue;
        }
        // An unmatched run may still end in a shorter one that opens a span.
        let run = run_len(text, start, '`');
        let body = start + run;
        let end = (1..=run)
            .rev()
            .find_map(|ticks| Some(closing_ticks(text, body, ticks)? + ticks));
        at = end.unwrap_or(body);
        out.push_str(&text[start..at]);
    }
    out + &text[at..]
}

/// The last `id` or `name` of each HTML tag.
fn html_ids(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('<').map(|len| at + len) {
        at = open + 1;
        if !text[at..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let name = text.len()
            - text[at..]
                .trim_start_matches(|c: char| c.is_ascii_alphanumeric())
                .len();
        let is_word = |c: char| c == '_' || c.is_ascii_alphanumeric();
        if text[name..].starts_with(is_word) {
            continue;
        }
        let Some(end) = text[name..].find('>').map(|len| name + len) else {
            continue;
        };
        let attribute = (name..end).rev().find_map(|key| {
            // The character before `key` ends a word.
            if !text.is_char_boundary(key) || text[..key].ends_with(is_word) {
                return None;
            }
            let rest = text.get(key..key + 2).map(str::to_ascii_lowercase)?;
            let key_len = if rest == "id" { 2 } else { 4 };
            let word = text.get(key..key + key_len)?;
            if key_len == 4 && !word.eq_ignore_ascii_case("name") {
                return None;
            }
            let value = text.get(key + key_len..end)?.strip_prefix("=")?;
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let value = &value[1..];
            let len = value.find(quote).filter(|len| *len > 0)?;
            Some((value[..len].to_owned(), key + key_len + 2 + len + 1))
        });
        if let Some((id, after)) = attribute {
            ids.push(id);
            at = after;
        }
    }
    ids
}

/// The files and folders of one commit, and how a path written in a guide finds one of them.
struct Snapshot {
    paths: HashSet<String>,
}

impl Snapshot {
    fn new(files: &[String]) -> Self {
        let mut paths: HashSet<String> = files.iter().cloned().collect();
        for file in files {
            let mut dir = dirname(file);
            while paths.insert(dir.to_owned()) {
                dir = dirname(dir);
            }
        }
        Self { paths }
    }

    fn has(&self, path: &str) -> bool {
        self.paths.contains(path.strip_suffix('/').unwrap_or(path))
    }

    /// The path `value` names in `guide`: from the guide's folder, its crate or the top.
    fn find(&self, guide: &str, value: &str) -> Option<String> {
        if value.starts_with(['/', '~']) {
            return None;
        }
        let mut package = dirname(guide);
        while package != "." && !self.paths.contains(&join(package, "Cargo.toml")) {
            package = dirname(package);
        }
        [dirname(guide), package, "."]
            .into_iter()
            .map(|base| join(base, value))
            .find(|path| self.has(path))
    }
}

/// The Rust names a code span refers to: `name()`, `snake_case`, `CamelCase` or `a::path`.
fn rust_names(value: &str) -> Option<Vec<&str>> {
    let path = value.strip_suffix("()").unwrap_or(value);
    let names: Vec<&str> = path.split("::").collect();
    let is_ident = |name: &&str| {
        name.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
            && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
    };
    if !names.iter().all(is_ident) {
        return None;
    }
    let bytes = path.as_bytes();
    let is_snake = bytes.windows(3).any(|around| {
        let is_lower = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        let (before, after) = (around[0], around[2]);
        around[1] == b'_'
            && ((is_lower(before) && is_lower(after))
                || (before.is_ascii_uppercase() && after.is_ascii_uppercase()))
    });
    let is_camel =
        bytes.iter().any(u8::is_ascii_uppercase) && bytes.iter().any(u8::is_ascii_lowercase);
    (names.len() > 1 || path.len() < value.len() || is_snake || is_camel).then_some(names)
}

/// The commit to compare with, or `None` when this clone doesn't hold `origin/main`.
fn base_commit(root: &Path, base: Option<&str>, log: &mut Log) -> Result<Option<String>, String> {
    let merge_base =
        |with| git(root, &["merge-base", "HEAD", with]).map(|out| out.trim().to_owned());
    if let Some(base) = base {
        return merge_base(base).map(Some);
    }
    let found = merge_base("origin/main").ok();
    if found.is_none() {
        log.info(
            "check-context: no merge base with origin/main here: skipping references to removed code",
        );
    }
    Ok(found)
}

struct Page {
    file: String,
    raw: String,
    text: String,
    spans: Vec<CodeSpan>,
}

struct Checker<'r, 'l, 'o> {
    root: &'r Path,
    log: &'l mut Log<'o>,
    problems: usize,
    files: Vec<String>,
    now: Snapshot,
}

impl Checker<'_, '_, '_> {
    /// `index` is where the problem starts in `text`, the page's raw text or its prose.
    fn report(&mut self, page: &Page, text: &str, index: usize, message: &str) {
        self.problems += 1;
        let line = line_of(text, index);
        self.log.problem(format!("{}:{line}: {message}", page.file));
    }

    fn check_links(&mut self, pages: &[Page]) -> Result<(), String> {
        let mut anchors: HashMap<String, HashSet<String>> = HashMap::new();
        for page in pages {
            let mut start = 0;
            for line in page.raw.split('\n') {
                if line.starts_with("<<<<<<< ") || line.starts_with(">>>>>>> ") {
                    self.report(page, &page.raw, start, "merge conflict marker");
                }
                start += line.len() + 1;
            }
            let body = blank(&page.text, page.spans.iter().map(|span| span.range.clone()));
            for LocalLink {
                index,
                value,
                target,
            } in local_links(&page.file, &body)
            {
                let problem = match target {
                    None => "invalid link",
                    Some((file, _)) if !self.now.has(&file) => "broken link",
                    Some((file, Some(fragment))) if file.ends_with(".md") => {
                        if !anchors.contains_key(&file) {
                            let ids = anchor_ids(&prose(&read(self.root, &file)?));
                            anchors.insert(file.clone(), ids);
                        }
                        if anchors[&file].contains(&fragment) {
                            continue;
                        }
                        "missing heading"
                    }
                    Some(_) => continue,
                };
                self.report(page, &page.text, index, &format!("{problem}: {value}"));
            }
        }
        Ok(())
    }

    /// Reports paths and Rust names in guides that `base` had and the working tree doesn't.
    fn check_removed(&mut self, pages: &[Page], base: &str) -> Result<(), String> {
        let root = self.root;
        let listed = git_paths(root, &["ls-tree", "-rz", "--name-only", base])?;
        let before = Snapshot::new(&listed);
        // Without rename detection the old path of a moved file is listed too.
        let changed = git_paths(
            root,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                base,
                "--",
                "*.rs",
            ],
        )?;
        let mut old_names: HashSet<String> = HashSet::new();
        let mut old_symbols: HashSet<String> = HashSet::new();
        for file in changed {
            if !before.has(&file) || !is_source(&file) {
                continue;
            }
            let source = git(root, &["show", &format!("{base}:{file}")])?;
            let in_file = |error: String| format!("{base}:{file}: {error}");
            old_names.extend(
                definable_names(&source)
                    .map_err(in_file)?
                    .into_iter()
                    .map(str::to_owned),
            );
            old_symbols.extend(extract_symbols(&source).map_err(in_file)?.into_keys());
        }

        /// A code span in a guide that names something `base` defined.
        struct Mention<'p> {
            page: &'p Page,
            index: usize,
            value: &'p str,
            words: Vec<&'p str>,
            symbol: Option<String>,
        }
        let mut mentions = Vec::new();
        for page in pages.iter().filter(|page| is_guide(&page.file)) {
            for span in &page.spans {
                let index = span.range.start;
                let value = page.text[span.content.clone()].trim();
                // A single word is more often a key or a name than a top-level folder.
                if value.contains(['/', '.'])
                    && let Some(previous) = before.find(&page.file, value)
                    && self.now.find(&page.file, value).is_none()
                {
                    let was = if value == previous {
                        String::new()
                    } else {
                        format!(" (was {previous})")
                    };
                    let message = format!("reference to removed path: {value}{was}");
                    self.report(page, &page.text, index, &message);
                }
                let Some(mut words) = rust_names(value) else {
                    continue;
                };
                let symbol = match words.as_slice() {
                    [.., owner, member] => Some(format!("{owner}::{member}")),
                    _ => None,
                };
                let symbol = symbol.filter(|symbol| old_symbols.contains(symbol));
                words.retain(|name| old_names.contains(*name));
                if !words.is_empty() || symbol.is_some() {
                    mentions.push(Mention {
                        page,
                        index,
                        value,
                        words,
                        symbol,
                    });
                }
            }
        }
        if mentions.is_empty() {
            return Ok(());
        }

        let mut used: HashSet<String> = HashSet::new();
        let mut symbols: HashSet<String> = HashSet::new();
        for file in self.files.iter().filter(|file| is_source(file)) {
            let source = read(root, file)?;
            if file.ends_with(".rs") {
                let in_file = |error: String| format!("{file}: {error}");
                let found = code_words(&source).map_err(in_file)?;
                used.extend(found.into_iter().map(str::to_owned));
                symbols.extend(extract_symbols(&source).map_err(in_file)?.into_keys());
            } else {
                used.extend(words(&source).map(str::to_owned));
            }
        }
        for mention in mentions {
            let gone = mention.words.iter().any(|word| !used.contains(*word))
                || mention
                    .symbol
                    .is_some_and(|symbol| !symbols.contains(&symbol));
            if gone {
                let message = format!("reference to removed Rust name: {}", mention.value);
                self.report(mention.page, &mention.page.text, mention.index, &message);
            }
        }
        Ok(())
    }
}

pub fn run(root: &Path, base: Option<&str>, log: &mut Log) -> Result<bool, String> {
    let mut files = git_paths(root, &["ls-files", "-z"])?;
    files.retain(|file| root.join(file).exists());
    let mut pages = Vec::new();
    for file in files.iter().filter(|file| file.ends_with(".md")) {
        if is_excluded(file) {
            continue;
        }
        let raw = read(root, file)?;
        let text = prose(&raw);
        let spans = code_spans(&text);
        pages.push(Page {
            file: file.clone(),
            raw,
            text,
            spans,
        });
    }
    let mut checker = Checker {
        root,
        log,
        problems: 0,
        now: Snapshot::new(&files),
        files,
    };
    checker.check_links(&pages)?;
    let base = base_commit(root, base, checker.log)?;
    if let Some(base) = &base {
        checker.check_removed(&pages, base)?;
    }
    let Checker { log, problems, .. } = checker;
    if problems > 0 {
        log.problem(format!("check-context: {problems} problem(s)"));
        return Ok(false);
    }
    let compared = base.map_or(String::new(), |base| {
        format!(", compared with {}", &base[..base.len().min(12)])
    });
    log.info(format!(
        "check-context: ok: {} pages{compared}",
        pages.len()
    ));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::testing::{TempRepo, capture};

    #[test]
    fn links_anchors_and_conflict_markers_are_checked() {
        let readme = [
            "[ok](docs/a.md#agentsname-overlay) [html](docs/a.md#sec) [dir](docs) [web](https://example.com/x) `[code](gone.md)`",
            "[gone](docs/gone.md \"it's gone\")",
            "[heading](docs/a.md#nope)",
            "```",
            "[fenced](gone.md)",
            "```",
            "```inline``` then [after-span](docs/gone2.md)",
            "<<<<<<< HEAD",
            "[bad](%zz.md)",
        ]
        .join("\n");
        let repo = TempRepo::new(&[
            ("README.md", &readme),
            (
                "docs/a.md",
                "# `[agents.<name>]` overlay\r\n<h2 id=\"sec\">Section</h2>\n",
            ),
            ("tests/fixtures/x.md", "[gone](gone.md)\n"),
        ]);
        repo.commit();
        let (result, output) = capture(|log| run(&repo.root, Some("HEAD"), log));
        assert_eq!(result, Ok(false));
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            [
                "README.md:8: merge conflict marker",
                "README.md:2: broken link: docs/gone.md",
                "README.md:3: missing heading: docs/a.md#nope",
                "README.md:7: broken link: docs/gone2.md",
                "README.md:9: invalid link: %zz.md",
                "check-context: 5 problem(s)",
            ]
        );
    }

    #[test]
    fn guides_may_not_name_code_the_branch_removed() {
        let repo = TempRepo::new(&[
            (
                "AGENTS.md",
                "`src/old.rs` `src/kept.rs` `never/existed.rs`\n\
                 `old_name` `old_call()` `OldType` `Kept::gone` `Kept::stays` `with_extension` `never_there`",
            ),
            ("crates/core/Cargo.toml", ""),
            ("crates/core/.context/notes.md", "`src/old.rs`\n"),
            ("crates/core/src/old.rs", ""),
            ("README.md", "`old_name` is history here\n"),
            ("src/old.rs", "struct OldType;"),
            (
                "src/kept.rs",
                "fn old_name() {} fn old_call() {} struct Kept; impl Kept { fn gone() {} fn stays() { p.with_extension() } }",
            ),
            ("src/other.rs", "fn gone() {}"),
        ]);
        let base = repo.commit();
        repo.git(&["rm", "-q", "src/old.rs", "crates/core/src/old.rs"]);
        repo.write(&[(
            "src/kept.rs",
            "// old_name moved\nstruct Kept; impl Kept { fn stays() {} }",
        )]);
        repo.commit();

        let (result, output) = capture(|log| run(&repo.root, Some(&base), log));
        assert_eq!(result, Ok(false));
        let mut lines: Vec<&str> = output.lines().collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                "AGENTS.md:1: reference to removed path: src/old.rs",
                "AGENTS.md:2: reference to removed Rust name: Kept::gone",
                "AGENTS.md:2: reference to removed Rust name: OldType",
                "AGENTS.md:2: reference to removed Rust name: old_call()",
                "AGENTS.md:2: reference to removed Rust name: old_name",
                "check-context: 6 problem(s)",
                "crates/core/.context/notes.md:1: reference to removed path: src/old.rs (was crates/core/src/old.rs)",
            ]
        );

        let (shallow, output) = capture(|log| run(&repo.root, None, log));
        assert_eq!(shallow, Ok(true));
        assert!(output.contains("no merge base with origin/main"));
        assert!(capture(|log| run(&repo.root, Some("nope"), log)).0.is_err());
    }
}
