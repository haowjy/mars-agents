//! A Rust tokenizer and the readings the checks take from it. It parses item boundaries only, so it
//! never needs to follow new expression syntax.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ident,
    Lifetime,
    Char,
    String,
    Number,
    Punct,
}

#[derive(Clone, Copy, Debug)]
pub struct Token<'a> {
    pub kind: Kind,
    pub text: &'a str,
    pub start: usize,
}

type Result<T> = std::result::Result<T, String>;

/// Tokens of `source` in order, without whitespace and comments.
pub fn tokenize(source: &str) -> Result<Vec<Token<'_>>> {
    let mut tokens = Vec::new();
    let mut at = 0;
    if let Some(rest) = source.strip_prefix("#!")
        && !rest.trim_start().starts_with('[')
    {
        at = source.find('\n').unwrap_or(source.len());
    }
    while let Some(first) = source[at..].chars().next() {
        let rest = &source[at..];
        if first.is_whitespace() || first == '\u{feff}' {
            at += first.len_utf8();
            continue;
        }
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with("/*") {
            at += block_comment(rest)
                .ok_or_else(|| format!("unterminated block comment at offset {at}"))?;
            continue;
        }
        let unterminated = || format!("unterminated string at offset {at}");
        let (kind, len) = if let Some(hashes) = raw_string_open(rest) {
            let len = raw_string(rest, hashes).ok_or_else(unterminated)?;
            (Kind::String, len)
        } else if let Some(len) = string(rest) {
            (Kind::String, len)
        } else if let Some(len) = char_literal(rest) {
            (Kind::Char, len)
        } else if let Some(len) = lifetime(rest) {
            (Kind::Lifetime, len)
        } else if let Some(len) = raw_ident(rest).or_else(|| ident(rest)) {
            (Kind::Ident, len)
        } else if first.is_ascii_digit() {
            (Kind::Number, number(rest))
        } else if first == '"' {
            return Err(unterminated());
        } else {
            (Kind::Punct, operator(rest).unwrap_or(first.len_utf8()))
        };
        tokens.push(Token {
            kind,
            text: &rest[..len],
            start: at,
        });
        at += len;
    }
    Ok(tokens)
}

fn block_comment(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let (mut depth, mut i) = (0, 0);
    while i + 1 < bytes.len() {
        match &bytes[i..i + 2] {
            b"/*" => depth += 1,
            b"*/" => depth -= 1,
            _ => {
                i += 1;
                continue;
            }
        }
        i += 2;
        if depth == 0 {
            return Some(i);
        }
    }
    None
}

/// Bytes of the `b` or `c` that may stand before a string.
fn string_prefix(rest: &str) -> usize {
    usize::from(rest.starts_with(['b', 'c']))
}

/// The number of `#` before the quote when a raw string starts here.
fn raw_string_open(rest: &str) -> Option<usize> {
    let after = rest[string_prefix(rest)..].strip_prefix('r')?;
    let quote = after.trim_start_matches('#');
    quote.starts_with('"').then_some(after.len() - quote.len())
}

fn raw_string(rest: &str, hashes: usize) -> Option<usize> {
    let body = string_prefix(rest) + 1 + hashes + 1;
    let close = format!("\"{}", "#".repeat(hashes));
    Some(body + rest[body..].find(&close)? + close.len())
}

fn string(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut i = string_prefix(rest);
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    loop {
        match bytes.get(i)? {
            b'"' => return Some(i + 1),
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
}

/// A quote opens a char literal only when an escape, or exactly one character and a quote, follow.
fn char_literal(rest: &str) -> Option<usize> {
    let body = rest.strip_prefix('b').unwrap_or(rest).strip_prefix('\'')?;
    let mut chars = body.chars();
    let tail = match chars.next()? {
        '\'' => return None,
        '\\' => match chars.next()? {
            'u' if chars.as_str().starts_with('{') => chars.as_str().split_once('}')?.1,
            'x' => chars.as_str().get(2..)?,
            _ => chars.as_str(),
        },
        _ => chars.as_str(),
    };
    Some(rest.len() - tail.strip_prefix('\'')?.len())
}

fn lifetime(rest: &str) -> Option<usize> {
    let name = rest.strip_prefix('\'')?;
    Some(1 + raw_ident(name).or_else(|| ident(name))?)
}

fn raw_ident(rest: &str) -> Option<usize> {
    Some(2 + ident(rest.strip_prefix("r#")?)?)
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

/// Outside literals and comments, Rust allows no other non-ASCII character than an identifier's.
fn is_ident_continue(c: char) -> bool {
    is_word(c) || (!c.is_ascii() && !c.is_whitespace())
}

fn is_word(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}

fn ident(rest: &str) -> Option<usize> {
    rest.starts_with(is_ident_start)
        .then(|| rest.len() - rest.trim_start_matches(is_ident_continue).len())
}

fn number(rest: &str) -> usize {
    let digits = |text: &str| {
        let after = text.trim_start_matches(|c: char| c == '_' || c.is_ascii_digit());
        text.len() - after.len()
    };
    let mut at = 0;
    if !rest.starts_with("0x") && !rest.starts_with("0o") && !rest.starts_with("0b") {
        at = digits(rest);
        // `1..2`, `1.max(2)` and `x.0.y` go on after the number.
        if let Some(fraction) = rest[at..].strip_prefix('.')
            && !fraction.starts_with(|c| c == '.' || is_ident_start(c))
        {
            at += 1 + digits(fraction);
        }
        if let Some(exponent) = rest[at..].strip_prefix(['e', 'E']) {
            let sign = usize::from(exponent.starts_with(['+', '-']));
            let len = digits(&exponent[sign..]);
            if len > 0 {
                at += 1 + sign + len;
            }
        }
    }
    rest.len() - rest[at..].trim_start_matches(is_word).len()
}

/// Only operators whose parts could also be valid apart (`a && b`, `a & &b`), or that readers match.
fn operator(rest: &str) -> Option<usize> {
    ["::", "->", "=>", "&&", "||", "..=", "...", ".."]
        .iter()
        .find(|text| rest.starts_with(**text))
        .map(|text| text.len())
}

/// The words (`\w+`) in `text`.
pub fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_word(c)).filter(|word| !word.is_empty())
}

fn is(tokens: &[Token], i: usize, text: &str) -> bool {
    tokens
        .get(i)
        .is_some_and(|token| token.text == text && token.kind != Kind::String)
}

fn is_ident(tokens: &[Token], i: usize) -> bool {
    tokens.get(i).is_some_and(|token| token.kind == Kind::Ident)
}

/// An identifier's name, without the `r#` of a raw one.
fn plain<'a>(token: &Token<'a>) -> &'a str {
    token.text.strip_prefix("r#").unwrap_or(token.text)
}

/// The bracket that closes `token`, when it opens a group.
fn closer(token: &Token) -> Option<&'static str> {
    match token.text {
        "(" => Some(")"),
        "[" => Some("]"),
        "{" => Some("}"),
        _ => None,
    }
}

fn is_closer(token: &Token) -> bool {
    matches!(token.text, ")" | "]" | "}")
}

/// Index just past the bracket group opening at `open`.
fn group_end(tokens: &[Token], open: usize) -> Result<usize> {
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        if closer(token).is_some() {
            depth += 1;
        } else if is_closer(token) {
            depth -= 1;
            if depth == 0 {
                return Ok(i + 1);
            }
        }
    }
    Err(match tokens.get(open) {
        Some(token) => format!("unclosed {} at offset {}", token.text, token.start),
        None => "expected a group at the end".to_owned(),
    })
}

/// Index just past the `<...>` opening at `open`, or `open` when there is none.
fn angles_end(tokens: &[Token], open: usize) -> Result<usize> {
    if !is(tokens, open, "<") {
        return Ok(open);
    }
    let mut depth = 0;
    let mut i = open;
    while i < tokens.len() {
        if closer(&tokens[i]).is_some() {
            i = group_end(tokens, i)?;
            continue;
        }
        if is(tokens, i, "<") {
            depth += 1;
        } else if is(tokens, i, ">") {
            depth -= 1;
            if depth == 0 {
                return Ok(i + 1);
            }
        }
        i += 1;
    }
    Err(format!("unclosed < at offset {}", tokens[open].start))
}

fn is_block_item(text: &str) -> bool {
    matches!(
        text,
        "fn" | "mod" | "impl" | "struct" | "enum" | "union" | "trait" | "macro_rules" | "extern"
    )
}

fn is_line_item(text: &str) -> bool {
    matches!(text, "use" | "const" | "static" | "type" | "let")
}

fn is_qualifier(text: &str) -> bool {
    matches!(
        text,
        "default" | "async" | "unsafe" | "safe" | "auto" | "const" | "extern"
    )
}

/// An attributed thing: an item, statement, field, variant or arm.
struct Item<'t, 'a> {
    attributes: Vec<&'t [Token<'a>]>,
    /// Set only for items and `let`.
    keyword: Option<&'a str>,
    /// The keyword's index.
    at: usize,
    end: usize,
}

fn read_item<'t, 'a>(tokens: &'t [Token<'a>], start: usize) -> Result<Item<'t, 'a>> {
    let mut i = start;
    let mut attributes = Vec::new();
    while is(tokens, i, "#") && is(tokens, i + 1, "[") {
        let end = group_end(tokens, i + 1)?;
        attributes.push(&tokens[i + 2..end - 1]);
        i = end;
    }
    if is(tokens, i, "pub") {
        i += 1;
        if is(tokens, i, "(") {
            i = group_end(tokens, i)?;
        }
    }
    let is_string = |j: usize| tokens.get(j).is_some_and(|t| t.kind == Kind::String);
    let qualifies = |j: usize| is_string(j) || tokens.get(j).is_some_and(|t| is_qualifier(t.text));
    let mut at = i;
    let mut j = i;
    while qualifies(j) {
        j += 1;
        if qualifies(j) || tokens.get(j).is_some_and(|t| is_block_item(t.text)) {
            at = j;
        }
    }
    let keyword = if is_string(at) {
        Some("extern")
    } else {
        tokens
            .get(at)
            .filter(|token| token.kind == Kind::Ident)
            .map(|token| token.text)
            .filter(|text| is_block_item(text) || is_line_item(text))
            .filter(|text| *text != "union" || is_ident(tokens, at + 1))
    };

    let mut end = i;
    while let Some(token) = tokens.get(end) {
        if token.kind != Kind::Punct {
            end += 1;
        } else if closer(token).is_some() {
            end = group_end(tokens, end)?;
            if token.text == "{" {
                // A block-like statement or arm without a keyword ends here; `x {}.y()` and
                // `a {},` go on.
                let goes_on = match keyword {
                    Some(keyword) => !is_block_item(keyword),
                    None => tokens.get(end).is_some_and(|next| {
                        matches!(next.text, "." | "," | ";" | "?" | "else" | "as")
                    }),
                };
                if !goes_on {
                    break;
                }
            }
        } else if is_closer(token) {
            break;
        } else if token.text == ";" || (token.text == "," && keyword.is_none()) {
            end += 1;
            break;
        } else if token.text == "<"
            && keyword.is_none()
            && end > 0
            && is_ident(tokens, end - 1)
            && tokens[end - 1].text.starts_with(char::is_uppercase)
        {
            end = angles_end(tokens, end)?;
        } else {
            end += 1;
        }
    }
    Ok(Item {
        attributes,
        keyword,
        at,
        end: end.max(start + 1),
    })
}

/// Whether a `cfg` predicate can equal `wanted` in a build without `test`.
fn cfg_can_be(tokens: &[Token], wanted: bool) -> Result<bool> {
    if tokens.len() == 1 {
        return Ok(tokens[0].text != "test" || !wanted);
    }
    if !is(tokens, 1, "(") {
        return Ok(true);
    }
    // A macro's `$(...)*` may stand here too, so a group can end past the last `)`.
    let close = tokens.len() - 1;
    let mut terms = Vec::new();
    let (mut start, mut i) = (2, 2);
    while i < close {
        if is(tokens, i, ",") {
            terms.push(&tokens[start..i]);
            start = i + 1;
        }
        i = if is(tokens, i, "(") {
            group_end(tokens, i)?
        } else {
            i + 1
        };
    }
    terms.push(&tokens[start..i]);
    terms.retain(|term| !term.is_empty());

    let head = tokens[0].text;
    if head == "not" {
        return terms
            .first()
            .map_or(Ok(true), |term| cfg_can_be(term, !wanted));
    }
    let every = (head == "all") == wanted;
    for term in terms {
        if cfg_can_be(term, wanted)? != every {
            return Ok(!every);
        }
    }
    Ok(every)
}

fn is_test_only(attribute: &[Token]) -> Result<bool> {
    if attribute.len() == 1 && is(attribute, 0, "test") {
        return Ok(true);
    }
    if !is(attribute, 0, "cfg") || attribute.len() < 3 {
        return Ok(false);
    }
    Ok(!cfg_can_be(&attribute[2..attribute.len() - 1], true)?)
}

/// `tokens` without anything that only a test build compiles.
fn without_tests<'a>(tokens: &[Token<'a>]) -> Result<Vec<Token<'a>>> {
    let mut kept: Vec<Token> = Vec::new();
    // The blocks around `i`: where each opens in `tokens`, and where its body starts in `kept`.
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    'tokens: while i < tokens.len() {
        if is(tokens, i, "#") && is(tokens, i + 1, "!") && is(tokens, i + 2, "[") {
            let end = group_end(tokens, i + 2)?;
            if is_test_only(&tokens[i + 3..end - 1])? {
                let Some((open, kept_start)) = blocks.pop() else {
                    return Ok(Vec::new());
                };
                kept.truncate(kept_start);
                i = group_end(tokens, open)?;
                kept.push(tokens[i - 1]);
                continue;
            }
        }
        if is(tokens, i, "#") && is(tokens, i + 1, "[") {
            let item = read_item(tokens, i)?;
            for attribute in item.attributes {
                if is_test_only(attribute)? {
                    i = item.end;
                    continue 'tokens;
                }
            }
        }
        kept.push(tokens[i]);
        if is(tokens, i, "{") {
            blocks.push((i, kept.len()));
        } else if is(tokens, i, "}") {
            blocks.pop();
        }
        i += 1;
    }
    Ok(kept)
}

/// Tokens a non-test build compiles, without comments and string literals.
pub fn runtime_tokens(source: &str) -> Result<Vec<Token<'_>>> {
    let mut tokens = without_tests(&tokenize(source)?)?;
    tokens.retain(|token| token.kind != Kind::String);
    Ok(tokens)
}

/// Every word in the code and string literals of `source`: comments don't count as a use.
pub fn code_words(source: &str) -> Result<HashSet<&str>> {
    let mut found = HashSet::new();
    for token in tokenize(source)? {
        match token.kind {
            Kind::Ident => {
                found.insert(plain(&token));
            }
            Kind::String => found.extend(words(token.text)),
            _ => {}
        }
    }
    Ok(found)
}

/// Names `source` may define: every identifier but the ones after a `.`, since a method call such
/// as `path.with_extension()` names something of another type.
pub fn definable_names(source: &str) -> Result<HashSet<&str>> {
    let tokens = tokenize(source)?;
    let names = tokens
        .iter()
        .enumerate()
        .filter(|(i, token)| token.kind == Kind::Ident && !(*i > 0 && is(&tokens, i - 1, ".")));
    Ok(names.map(|(_, token)| plain(token)).collect())
}

/// A path as written, with the inline modules around it.
pub struct WrittenPath<'a> {
    pub segments: Vec<&'a str>,
    pub scope: Vec<&'a str>,
    pub start: usize,
}

/// An out-of-line `mod name;`, with the inline modules around it.
pub struct ModDeclaration<'a> {
    pub name: &'a str,
    pub scope: Vec<&'a str>,
}

/// The paths written in some tokens, `use` trees expanded, and the module files they declare.
pub struct Paths<'t, 'a> {
    tokens: &'t [Token<'a>],
    pub paths: Vec<WrittenPath<'a>>,
    pub mods: Vec<ModDeclaration<'a>>,
}

pub fn read_paths<'t, 'a>(tokens: &'t [Token<'a>]) -> Result<Paths<'t, 'a>> {
    let mut read = Paths {
        tokens,
        paths: Vec::new(),
        mods: Vec::new(),
    };
    read.walk(0, tokens.len(), &[])?;
    Ok(read)
}

impl<'a> Paths<'_, 'a> {
    fn add_use(&mut self, segments: &[Token<'a>], scope: &[&'a str]) {
        self.paths.push(WrittenPath {
            segments: segments.iter().map(|token| token.text).collect(),
            scope: scope.to_vec(),
            start: segments.last().map_or(0, |token| token.start),
        });
    }

    fn use_tree(&mut self, mut i: usize, prefix: &[Token<'a>], scope: &[&'a str]) -> Result<usize> {
        let tokens = self.tokens;
        let mut segments = prefix.to_vec();
        loop {
            if is(tokens, i, "::") {
                i += 1;
            }
            if is(tokens, i, "{") {
                let end = group_end(tokens, i)?;
                i += 1;
                while i < end - 1 {
                    i = self.use_tree(i, &segments, scope)?;
                    if is(tokens, i, ",") {
                        i += 1;
                    }
                }
                return Ok(end);
            }
            if is(tokens, i, "$") {
                // A macro fills in the rest: what stands before it is still used.
                if segments.len() > 1 {
                    self.add_use(&segments, scope);
                }
                while i < tokens.len() && !matches!(tokens[i].text, ";" | "," | "}") {
                    i = match closer(&tokens[i]) {
                        Some(_) => group_end(tokens, i)?,
                        None => i + 1,
                    };
                }
                return Ok(i);
            }
            if !is_ident(tokens, i) && !is(tokens, i, "*") {
                return Err(match tokens.get(i) {
                    Some(token) => format!("unreadable use at offset {}", token.start),
                    None => "unreadable use at the end".to_owned(),
                });
            }
            segments.push(tokens[i]);
            i += 1;
            if is(tokens, i, "::") {
                continue;
            }
            self.add_use(&segments, scope);
            return Ok(if is(tokens, i, "as") { i + 2 } else { i });
        }
    }

    fn walk(&mut self, start: usize, end: usize, scope: &[&'a str]) -> Result<()> {
        let tokens = self.tokens;
        let mut i = start;
        while i < end {
            // `impl Trait + use<'a>` and a macro's `use $path` name nothing to read.
            if is(tokens, i, "use") && !is(tokens, i + 1, "<") && !is(tokens, i + 1, "$") {
                i = self.use_tree(i + 1, &[], scope)?;
            } else if is(tokens, i, "mod") && is_ident(tokens, i + 1) {
                let name = plain(&tokens[i + 1]);
                if is(tokens, i + 2, "{") {
                    let close = group_end(tokens, i + 2)?;
                    self.walk(i + 3, close - 1, &[scope, &[name]].concat())?;
                    i = close;
                } else {
                    let scope = scope.to_vec();
                    self.mods.push(ModDeclaration { name, scope });
                    i += 2;
                }
            } else if is_ident(tokens, i) {
                let start = tokens[i].start;
                let mut segments = vec![tokens[i].text];
                while is(tokens, i + 1, "::") && is_ident(tokens, i + 2) {
                    segments.push(tokens[i + 2].text);
                    i += 2;
                }
                if segments.len() > 1 {
                    let scope = scope.to_vec();
                    self.paths.push(WrittenPath {
                        segments,
                        scope,
                        start,
                    });
                }
                i += 1;
            } else {
                i += 1;
            }
        }
        Ok(())
    }
}

fn is_jump(token: &Token) -> bool {
    matches!(token.text, "return" | "break" | "continue")
}

/// Whether a `(` after `before` opens arguments or parameters, rather than a tuple or a group.
fn is_called(before: &Token) -> bool {
    match before.kind {
        Kind::Ident => !matches!(
            before.text,
            "return"
                | "in"
                | "if"
                | "match"
                | "while"
                | "break"
                | "else"
                | "let"
                | "mut"
                | "ref"
                | "as"
                | "move"
                | "yield"
        ),
        _ => matches!(before.text, ")" | "]" | ">" | "!" | "?"),
    }
}

/// `tokens` as text, with what `cargo fmt` may add or remove settled one way: trailing commas,
/// the `;` after a block's last `return`, `break` or `continue`, and braces around a match arm or
/// closure body that is one expression.
fn normalize(tokens: &[Token]) -> Result<String> {
    let mut normalizer = Normalizer {
        tokens,
        out: Vec::new(),
    };
    normalizer.walk(0, tokens.len())?;
    Ok(normalizer.out.join(" "))
}

struct Normalizer<'t, 'a> {
    tokens: &'t [Token<'a>],
    out: Vec<Cow<'a, str>>,
}

impl Normalizer<'_, '_> {
    fn drop_comma(&mut self) {
        if self.out.last().is_some_and(|last| last == ",") {
            self.out.pop();
        }
    }

    fn group(&mut self, open: usize, close: usize, closer: &'static str) -> Result<()> {
        let text = self.tokens[open].text;
        let called = open > 0 && is_called(&self.tokens[open - 1]);
        self.out.push(text.to_owned().into());
        let end = match text {
            "{" => self.body_end(open + 1, close)?,
            _ => close,
        };
        let commas = self.walk(open + 1, end)?;
        // `(a,)` is a tuple and `(a)` is not.
        if called || text != "(" || commas != 1 {
            self.drop_comma();
        }
        self.out.push(closer.into());
        Ok(())
    }

    /// Writes `start..end`; returns the commas outside any nested group.
    fn walk(&mut self, start: usize, end: usize) -> Result<usize> {
        let tokens = self.tokens;
        let mut commas = 0;
        let mut i = start;
        while i < end {
            let token = &tokens[i];
            if let Some(closer) = closer(token) {
                let after = group_end(tokens, i)?;
                let before = if i > 0 { tokens[i - 1].text } else { "" };
                let is_arm = before == "=>";
                if token.text == "{" && (is_arm || before == "|" || before == "||") {
                    let body_end = self.body_end(i + 1, after - 1)?;
                    if body_end > i + 1 && !self.has_statement(i + 1, body_end)? {
                        self.walk(i + 1, body_end)?;
                        if is_arm && !is(tokens, after, ",") {
                            self.out.push(",".into());
                        }
                        i = after;
                        continue;
                    }
                }
                self.group(i, after - 1, closer)?;
                let drops_comma = is_arm && token.text == "{" && is(tokens, after, ",");
                i = after + usize::from(drops_comma);
                continue;
            }
            match token.text {
                "," => commas += 1,
                ">" => self.drop_comma(),
                _ => {}
            }
            self.out.push(match token.kind {
                Kind::String if raw_string_open(token.text).is_none() => {
                    join_continued_lines(token.text).into()
                }
                _ => token.text.into(),
            });
            i += 1;
        }
        Ok(commas)
    }

    /// `end` of a block's tokens, before the `;` of a last statement that jumps.
    fn body_end(&self, start: usize, end: usize) -> Result<usize> {
        let tokens = self.tokens;
        if end == start || !is(tokens, end - 1, ";") {
            return Ok(end);
        }
        let mut statement = start;
        let mut i = start;
        while i < end - 1 {
            if closer(&tokens[i]).is_some() {
                let is_block = tokens[i].text == "{";
                i = group_end(tokens, i)?;
                if is_block && is_jump(&tokens[i]) {
                    statement = i;
                }
                continue;
            }
            i += 1;
            if tokens[i - 1].text == ";" {
                statement = i;
            }
        }
        Ok(if is_jump(&tokens[statement]) {
            end - 1
        } else {
            end
        })
    }

    fn has_statement(&self, start: usize, end: usize) -> Result<bool> {
        let mut i = start;
        while i < end {
            if self.tokens[i].text == ";" {
                return Ok(true);
            }
            i = match closer(&self.tokens[i]) {
                Some(_) => group_end(self.tokens, i)?,
                None => i + 1,
            };
        }
        Ok(false)
    }
}

/// A string literal's text without each `\` at a line's end and the indentation it skips.
fn join_continued_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let escaped = &rest[at + 1..];
        if escaped.starts_with('\n') || escaped.starts_with("\r\n") {
            rest = escaped.trim_start();
        } else {
            let len = 1 + escaped.chars().next().map_or(0, char::len_utf8);
            out.push_str(&rest[at..at + len]);
            rest = &rest[at + len..];
        }
    }
    out + rest
}

fn item_name<'a>(tokens: &[Token<'a>], item: &Item<'_, 'a>) -> Option<&'a str> {
    if !matches!(
        item.keyword?,
        "fn" | "struct" | "enum" | "union" | "const" | "static" | "type" | "trait"
    ) {
        return None;
    }
    let at = item.at + 1 + usize::from(is(tokens, item.at + 1, "mut"));
    is_ident(tokens, at).then(|| plain(&tokens[at]))
}

/// The type an `impl` header is for: `Foo` in `impl<T> fmt::Display for a::Foo<T> where ...`.
fn impl_type<'a>(tokens: &[Token<'a>], at: usize, open: usize) -> Result<Option<&'a str>> {
    let mut name = None;
    let mut i = angles_end(tokens, at + 1)?;
    while i < open && !is(tokens, i, "where") {
        if is(tokens, i, "<") {
            i = angles_end(tokens, i)?;
            continue;
        }
        if is(tokens, i, "for") && !is(tokens, i + 1, "<") {
            name = None;
        } else if is_ident(tokens, i) {
            name = Some(plain(&tokens[i]));
        }
        i += 1;
    }
    Ok(name)
}

/// The items in `start..end`, each with where it starts.
fn read_items<'t, 'a>(
    tokens: &'t [Token<'a>],
    start: usize,
    end: usize,
) -> Result<Vec<(usize, Item<'t, 'a>)>> {
    let mut items = Vec::new();
    let mut i = start;
    while i < end {
        if is(tokens, i, "#") && is(tokens, i + 1, "!") && is(tokens, i + 2, "[") {
            i = group_end(tokens, i + 2)?;
            continue;
        }
        let item = read_item(tokens, i)?;
        let next = item.end;
        items.push((i, item));
        i = next;
    }
    Ok(items)
}

/// Normalized text of each top-level item and each `Type::member` of an `impl` or `trait`, test
/// code left out. A name declared more than once (per `cfg`, or by several trait impls) holds all
/// its declarations, so a change to any of them shows.
pub fn extract_symbols(source: &str) -> Result<BTreeMap<String, String>> {
    let tokens = without_tests(&tokenize(source)?)?;
    let mut symbols: BTreeMap<String, String> = BTreeMap::new();
    let mut add = |name: String, text: String| {
        symbols
            .entry(name)
            .and_modify(|all| {
                all.push('\n');
                all.push_str(&text);
            })
            .or_insert(text);
    };
    for (start, item) in read_items(&tokens, 0, tokens.len())? {
        let name = item_name(&tokens, &item);
        if let Some(name) = name {
            add(name.to_owned(), normalize(&tokens[start..item.end])?);
        }
        if !matches!(item.keyword, Some("impl" | "trait")) {
            continue;
        }
        let Some(open) = (item.at..item.end).find(|i| is(&tokens, *i, "{")) else {
            continue;
        };
        let owner = match name {
            Some(name) => Some(name),
            None => impl_type(&tokens, item.at, open)?,
        };
        let Some(owner) = owner else { continue };
        let header = normalize(&tokens[start..open])?;
        for (start, member) in read_items(&tokens, open + 1, item.end - 1)? {
            if let Some(name) = item_name(&tokens, &member) {
                let text = normalize(&tokens[start..member.end])?;
                add(format!("{owner}::{name}"), format!("{header} {text}"));
            }
        }
    }
    Ok(symbols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(source: &str) -> Vec<&str> {
        let tokens = tokenize(source).unwrap();
        tokens.iter().map(|token| token.text).collect()
    }

    fn names(source: &str) -> Vec<String> {
        extract_symbols(source).unwrap().into_keys().collect()
    }

    #[test]
    fn literals_lifetimes_and_comments_are_told_apart() {
        assert_eq!(texts("/* a /* nested */ b */ r#type // tail"), ["r#type"]);
        let quoted: Vec<&str> =
            tokenize(r#"fn f<'a>(x: &'a str) { ('a', '\'', '"', b'x', '\u{1F600}', 'é') }"#)
                .unwrap()
                .iter()
                .filter(|token| matches!(token.kind, Kind::Char | Kind::Lifetime))
                .map(|token| token.text)
                .collect();
        assert_eq!(
            quoted,
            [
                "'a",
                "'a",
                "'a'",
                r"'\''",
                "'\"'",
                "b'x'",
                r"'\u{1F600}'",
                "'é'"
            ]
        );
        assert_eq!(
            texts(r###"r#"a " // b"# br"\" c"x" "\"}" 1..=2 1.5 x.0"###),
            [
                r##"r#"a " // b"#"##,
                r#"br"\""#,
                r#"c"x""#,
                r#""\"}""#,
                "1",
                "..=",
                "2",
                "1.5",
                "x",
                ".",
                "0",
            ]
        );
        let error = |source| tokenize(source).unwrap_err();
        assert!(error("\"open").contains("unterminated string"));
        assert!(error("/* open").contains("unterminated block comment"));
    }

    #[test]
    fn formatting_and_comments_leave_a_symbols_text_alone_code_changes_do_not() {
        let symbol = |source: &str| extract_symbols(source).unwrap()["f"].clone();
        let compact = symbol(
            "fn f(a: A, b: B) -> (T,) { match a { X => g(1), Y => { h(); } Z => return (1,) } b.map(|x| x + 1); if c { return } }",
        );
        let wrapped = symbol(
            "
    /// Docs.
    fn f(
        a: A,
        b: B, // why
    ) -> (T,) {
        match a {
            X => {
                g(1)
            }
            Y => { h(); },
            Z => return (1,),
        }
        b.map(|x| {
            x + 1
        });
        if c {
            return;
        }
    }",
        );
        assert_eq!(wrapped, compact);
        for (one, other) in [
            ("fn f() { (a,) }", "fn f() { (a) }"),
            ("fn f() { a & &b }", "fn f() { a && b }"),
            ("fn f() { g(); }", "fn f() { g() }"),
            (r#"fn f() { "a  b" }"#, r#"fn f() { "a b" }"#),
        ] {
            assert_ne!(symbol(one), symbol(other));
        }
    }

    #[test]
    fn items_members_and_only_non_test_code_are_extracted() {
        let source = r#"
    #![allow(dead_code)]
    pub(crate) const fn first<const N: usize>() -> [u8; N] { [0; N] }
    static mut COUNT: usize = 0;
    pub const TABLE: &[S] = &[S { a: 1 }];
    type Alias<T> = Vec<T>;
    enum E { A, B }
    union U { a: u8 }
    struct Unit;
    struct S { a: u8 }
    impl<'a, T: Into<Vec<u8>>> fmt::Display for inner::S<T> where T: Copy {
        const LIMIT: usize = 1;
        async fn show(&self) { fn nested() {} }
    }
    trait Tr { fn required(&self); fn provided(&self) {} }
    unsafe extern "C" fn callback() {}
    macro_rules! m { ($x:expr) => { struct FromMacro; } }
    #[cfg(unix)] fn split() { 1 }
    #[cfg(windows)] fn split() { 2 }
    #[cfg(test)] fn helper() {}
    #[cfg(all(test, unix))] impl S { fn only_test(&self) {} }
    #[cfg(not(test))] fn real() {}
    #[cfg(any(test, feature = "x"))] fn maybe() {}
    #[cfg(test)] mod tests { struct Hidden; }
  "#;
        assert_eq!(
            names(source),
            [
                "Alias",
                "COUNT",
                "E",
                "S",
                "S::LIMIT",
                "S::show",
                "TABLE",
                "Tr",
                "Tr::provided",
                "Tr::required",
                "U",
                "Unit",
                "callback",
                "first",
                "maybe",
                "real",
                "split",
            ]
        );
        let split = &extract_symbols(source).unwrap()["split"];
        let (first, second) = split.split_once('\n').unwrap();
        assert!(first.contains('1') && second.contains('2'));
    }

    #[test]
    fn paths_come_from_use_trees_and_expressions_not_strings_comments_or_tests() {
        let tokens = runtime_tokens(
            r#"
      use crate::{a::{self, B as C}, d::*};
      // crate::comment::x
      fn f() -> crate::e::E { std::fs::read("crate::string::x"); }
      #[cfg(test)] use crate::testing::T;
      fn g(#[cfg(test)] x: crate::testing::U, y: V) {}
      mod tests_support { use super::h::H; }
      mod inline_tests { #![cfg(test)] use std::env; }
      macro_rules! m { ($x:ident) => { use crate::$x; use std::fs::$x; }; }
    "#,
        )
        .unwrap();
        let paths = read_paths(&tokens).unwrap().paths;
        let paths: Vec<String> = paths.iter().map(|path| path.segments.join("::")).collect();
        assert_eq!(
            paths,
            [
                "crate::a::self",
                "crate::a::B",
                "crate::d::*",
                "crate::e::E",
                "std::fs::read",
                "super::h::H",
                "std::fs",
            ]
        );
        assert_eq!(
            names("pub fn kept() {}\nmod t { #![cfg(test)] fn hidden() {} }\npub fn also() {}"),
            ["also", "kept"]
        );
    }
}
