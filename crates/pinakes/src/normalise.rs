//! Normalising a reference after any reader has filled it.

use crate::diag::Diagnostic;
use crate::id::{self, IdKind};
use crate::model::Reference;
use crate::text::{clean_line_counted, clean_lines_counted, Stripped};

fn push_stripped(diags: &mut Vec<Diagnostic>, field: &str, stripped: Stripped, emptied: bool) {
    let suffix = if emptied { "; value became empty" } else { "" };
    if stripped.controls > 0 {
        diags.push(
            Diagnostic::warning(
                "text.control-chars",
                format!(
                    "Removed {} control character(s) from {field}{suffix}",
                    stripped.controls
                ),
            )
            .field(field),
        );
    }
    if stripped.boms > 0 {
        diags.push(
            Diagnostic::info(
                "text.bom",
                format!(
                    "Removed {} byte-order mark(s) from {field}{suffix}",
                    stripped.boms
                ),
            )
            .field(field),
        );
    }
}

/// Put a reference's identifiers in normal form, find identifiers hiding in its URL or DOI,
/// and tidy page ranges and whitespace. Values that do not validate are kept as they were and
/// reported. Safe to run more than once.
pub fn normalise(r: &mut Reference) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for (name, field) in [
        ("citation-key", &mut r.citation_key),
        ("title", &mut r.title),
        ("title-short", &mut r.title_short),
        ("container-title", &mut r.container_title),
        ("container-title-short", &mut r.container_title_short),
        ("collection-title", &mut r.collection_title),
        ("publisher", &mut r.publisher),
        ("publisher-place", &mut r.publisher_place),
        ("volume", &mut r.volume),
        ("issue", &mut r.issue),
        ("number", &mut r.number),
        ("page", &mut r.page),
        ("edition", &mut r.edition),
        ("genre", &mut r.genre),
        ("language", &mut r.language),
        ("URL", &mut r.url),
        ("DOI", &mut r.doi),
        ("PMID", &mut r.pmid),
        ("PMCID", &mut r.pmcid),
        ("ISBN", &mut r.isbn),
        ("ISSN", &mut r.issn),
        ("custom.arxiv", &mut r.arxiv),
        ("custom.accession-number", &mut r.accession),
        ("custom.database", &mut r.database),
    ] {
        if let Some(v) = field {
            let (clean, stripped) = clean_line_counted(v);
            let emptied = clean.is_empty();
            push_stripped(&mut diags, name, stripped, emptied);
            *field = (!emptied).then_some(clean);
        }
    }
    for (name, field) in [("abstract", &mut r.abstract_text), ("note", &mut r.note)] {
        if let Some(v) = field {
            let (clean, stripped) = clean_lines_counted(v);
            let emptied = clean.is_empty();
            push_stripped(&mut diags, name, stripped, emptied);
            *field = (!emptied).then_some(clean);
        }
    }
    for (role, names) in [("author", &mut r.author), ("editor", &mut r.editor)] {
        let mut stripped = Stripped::default();
        for n in names.iter_mut() {
            for part in [
                &mut n.family,
                &mut n.given,
                &mut n.particle,
                &mut n.dropping_particle,
                &mut n.suffix,
                &mut n.literal,
            ] {
                if let Some(v) = part {
                    let (clean, s) = clean_line_counted(v);
                    stripped.add(s);
                    *part = (!clean.is_empty()).then_some(clean);
                }
            }
        }
        // A name with nothing left in it is no name.
        names.retain(|n| !n.is_empty() || has_unknown_extra(n));
        push_stripped(&mut diags, role, stripped, false);
    }
    for (name, date) in [("issued", &mut r.issued), ("accessed", &mut r.accessed)] {
        if let Some(d) = date {
            let mut stripped = Stripped::default();
            for part in [&mut d.literal, &mut d.raw] {
                if let Some(v) = part {
                    let (clean, s) = clean_line_counted(v);
                    stripped.add(s);
                    *part = (!clean.is_empty()).then_some(clean);
                }
            }
            push_stripped(&mut diags, name, stripped, false);
        }
    }
    let mut pt_stripped = Stripped::default();
    r.publication_types = r
        .publication_types
        .iter()
        .map(|t| {
            let (clean, s) = clean_line_counted(t);
            pt_stripped.add(s);
            clean
        })
        .filter(|t| !t.is_empty())
        .collect();
    push_stripped(&mut diags, "custom.publication-type", pt_stripped, false);
    // Keywords are a set of single terms: every format but CSL-JSON separates them with
    // commas or semicolons, so a keyword cannot hold one.
    let mut kw_stripped = Stripped::default();
    r.keywords = r
        .keywords
        .iter()
        .flat_map(|k| k.split([',', ';']))
        .map(|k| {
            let (clean, s) = clean_line_counted(k);
            kw_stripped.add(s);
            clean
        })
        .filter(|k| !k.is_empty())
        .collect();
    push_stripped(&mut diags, "keyword", kw_stripped, false);
    if let Some(p) = &r.page {
        let fixed = page_range(p);
        r.page = (!fixed.is_empty()).then_some(fixed);
    }

    if r.doi.is_none() {
        if let Some(u) = &r.url {
            if u.to_ascii_lowercase().contains("doi.org/10.") {
                r.doi = id::doi(u);
            }
        }
    }
    identifiers_from_note(r);
    if r.arxiv.is_none() {
        let from_doi = r
            .doi
            .as_deref()
            .filter(|d| d.starts_with("10.48550/arxiv."))
            .and_then(id::arxiv);
        let from_url = r
            .url
            .as_deref()
            .filter(|u| u.to_ascii_lowercase().contains("arxiv.org/"))
            .and_then(id::arxiv);
        r.arxiv = from_doi.or(from_url);
    }

    // A PMCID in the PMID column is a common spreadsheet slip; move it where it belongs.
    if let Some(p) = r
        .pmid
        .as_deref()
        .filter(|p| id::pmid(p).is_none())
        .and_then(id::pmcid)
    {
        if r.pmcid
            .as_deref()
            .and_then(id::pmcid)
            .is_none_or(|have| have == p)
        {
            diags.push(Diagnostic::warning(
                "id.pmcid-as-pmid",
                format!("{p} is a PMCID, not a PMID; moved it to the PMCID field"),
            ));
            r.pmcid = Some(p);
            r.pmid = None;
        }
    }
    let mut check = |kind: IdKind, slot: &mut Option<String>| {
        let Some(raw) = slot.clone() else { return };
        if raw.trim().is_empty() {
            *slot = None;
            return;
        }
        // ISBN and ISSN fields often hold several values; normalise each and report any invalid
        // token instead of dropping it silently.
        if matches!(kind, IdKind::Isbn | IdKind::Issn) {
            if let Some(parts) = split_multi_id(kind, &raw) {
                let mut good = Vec::new();
                let mut bad = Vec::new();
                for p in parts {
                    match id::normalise(kind, p) {
                        Ok(v) => good.push(v),
                        Err(err) => bad.push(err),
                    }
                }
                if !good.is_empty() {
                    for err in &bad {
                        diags.push(
                            Diagnostic::warning(
                                code_for(kind),
                                format!("{err}; dropped it from {}", field_for(kind)),
                            )
                            .field(field_for(kind)),
                        );
                    }
                    *slot = Some(good.join(" "));
                    return;
                }
            }
        }
        match id::normalise(kind, &raw) {
            Ok(v) => *slot = Some(v),
            Err(e) => {
                diags.push(
                    Diagnostic::warning(code_for(kind), format!("{e}; kept it as written"))
                        .field(field_for(kind)),
                );
                *slot = Some(raw.trim().to_string());
            }
        }
    };
    check(IdKind::Doi, &mut r.doi);
    check(IdKind::Pmid, &mut r.pmid);
    check(IdKind::Pmcid, &mut r.pmcid);
    check(IdKind::Isbn, &mut r.isbn);
    check(IdKind::Issn, &mut r.issn);
    check(IdKind::Arxiv, &mut r.arxiv);

    let mut seen = std::collections::HashSet::new();
    r.keywords
        .retain(|k| !k.trim().is_empty() && seen.insert(k.trim().to_lowercase()));
    diags
}

fn code_for(kind: IdKind) -> &'static str {
    match kind {
        IdKind::Doi => "id.invalid-doi",
        IdKind::Pmid => "id.invalid-pmid",
        IdKind::Pmcid => "id.invalid-pmcid",
        IdKind::Isbn => "id.invalid-isbn",
        IdKind::Issn => "id.invalid-issn",
        IdKind::Arxiv => "id.invalid-arxiv",
    }
}

fn field_for(kind: IdKind) -> &'static str {
    match kind {
        IdKind::Doi => "DOI",
        IdKind::Pmid => "PMID",
        IdKind::Pmcid => "PMCID",
        IdKind::Isbn => "ISBN",
        IdKind::Issn => "ISSN",
        IdKind::Arxiv => "custom.arxiv",
    }
}

/// Whether `n.extra` holds an unknown CSL-JSON member or a non-text raw value (as opposed to
/// only raw text/number copies of known name parts kept by the CSL-JSON reader).
fn has_unknown_extra(n: &crate::model::Name) -> bool {
    const NAME_PARTS: &[&str] = &[
        "family",
        "given",
        "non-dropping-particle",
        "dropping-particle",
        "suffix",
        "literal",
    ];
    n.extra.iter().any(|(k, v)| {
        !NAME_PARTS.contains(&k.as_str())
            || !matches!(
                v,
                serde_json::Value::String(_) | serde_json::Value::Number(_)
            )
    })
}

/// Split an ISBN or ISSN field into identifier units separated by `;`, `,`, line breaks, or
/// spaces. Parenthetical qualifiers such as `(Print)` or `(pbk.)` stay attached to the
/// preceding identifier, and spaced ISBNs stay grouped. A single unit returns `None`.
fn split_multi_id(kind: IdKind, raw: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    for seg in split_top_level_delims(raw) {
        parts.extend(split_segment_units(kind, seg));
    }
    (parts.len() > 1).then_some(parts)
}

/// Split `s` on `;`, `,`, or `\n` outside parentheses.
fn split_top_level_delims(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ';' | ',' | '\n' if depth == 0 => {
                let piece = s[start..i].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

/// Split `s` into byte-range atoms: balanced `(...)` groups stay intact, and other text splits
/// on whitespace or before `(`.
fn scan_atoms(s: &str) -> Vec<(usize, usize)> {
    let mut paren_end = std::collections::HashMap::new();
    if s.contains('(') {
        let mut stack = Vec::new();
        for (idx, c) in s.char_indices() {
            match c {
                '(' => stack.push(idx),
                ')' => {
                    if let Some(open) = stack.pop() {
                        paren_end.insert(open, idx + 1);
                    }
                }
                _ => {}
            }
        }
    }
    let mut atoms = Vec::new();
    let mut i = 0;
    while i < s.len() {
        while i < s.len() {
            let ch = s[i..].chars().next().unwrap();
            if ch.is_whitespace() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        if i >= s.len() {
            break;
        }
        let start = i;
        if let Some(&e) = paren_end.get(&start) {
            atoms.push((start, e));
            i = e;
            continue;
        }
        while i < s.len() {
            let ch = s[i..].chars().next().unwrap();
            if ch.is_whitespace() || (i > start && ch == '(') {
                break;
            }
            i += ch.len_utf8();
        }
        atoms.push((start, i));
    }
    atoms
}

fn is_paren_group(s: &str, range: (usize, usize)) -> bool {
    let tok = &s[range.0..range.1];
    tok.starts_with('(') && tok.ends_with(')')
}

fn is_id_prefix(kind: IdKind, tok: &str) -> bool {
    let prefixes: &[&str] = match kind {
        IdKind::Isbn => &[
            "isbn-13:", "isbn-10:", "isbn13:", "isbn10:", "isbn:", "isbn",
        ],
        IdKind::Issn => &["eissn:", "issn:", "issn"],
        _ => &[],
    };
    prefixes.iter().any(|p| tok.eq_ignore_ascii_case(p))
}

fn isbn_token_digits(tok: &str) -> Option<usize> {
    let mut digits = 0usize;
    for c in tok.chars() {
        if c.is_ascii_digit() || matches!(c, 'X' | 'x') {
            digits += 1;
        } else if !matches!(c, '-' | '\u{2010}'..='\u{2015}') {
            return None;
        }
    }
    (digits > 0).then_some(digits)
}

fn strip_attached_isbn_prefix(tok: &str) -> &str {
    for p in ["isbn-13:", "isbn-10:", "isbn13:", "isbn10:", "isbn:"] {
        if tok.len() > p.len()
            && tok.is_char_boundary(p.len())
            && tok[..p.len()].eq_ignore_ascii_case(p)
        {
            return &tok[p.len()..];
        }
    }
    tok
}

fn split_segment_units(kind: IdKind, seg: &str) -> Vec<&str> {
    let atoms = scan_atoms(seg);
    let mut units = Vec::new();
    let mut i = 0;
    while i < atoms.len() {
        let unit_start = atoms[i].0;
        let tok = &seg[atoms[i].0..atoms[i].1];
        if is_paren_group(seg, atoms[i]) {
            units.push(tok);
            i += 1;
            continue;
        }
        if is_id_prefix(kind, tok) && i + 1 < atoms.len() && !is_paren_group(seg, atoms[i + 1]) {
            i += 1;
        }
        let body_start_idx = i;
        let mut body_end_idx = i;
        if kind == IdKind::Isbn {
            let first_tok = strip_attached_isbn_prefix(&seg[atoms[i].0..atoms[i].1]);
            if let Some(first_digits) = isbn_token_digits(first_tok) {
                if first_digits < 10 {
                    let mut total = first_digits;
                    let mut best_valid = None;
                    let mut best_len = None;
                    let mut j = i + 1;
                    while j < atoms.len() {
                        let Some(d) = isbn_token_digits(&seg[atoms[j].0..atoms[j].1]) else {
                            break;
                        };
                        total += d;
                        if total > 13 {
                            break;
                        }
                        if total == 10 || total == 13 {
                            let candidate = &seg[atoms[body_start_idx].0..atoms[j].1];
                            if id::isbn(candidate).is_ok() {
                                best_valid = Some(j);
                            } else if best_len.is_none() {
                                best_len = Some(j);
                            }
                        }
                        j += 1;
                    }
                    if let Some(end_j) = best_valid.or(best_len) {
                        body_end_idx = end_j;
                    }
                }
            }
        }
        let mut unit_end = atoms[body_end_idx].1;
        i = body_end_idx + 1;
        while i < atoms.len() && is_paren_group(seg, atoms[i]) {
            unit_end = atoms[i].1;
            i += 1;
        }
        units.push(&seg[unit_start..unit_end]);
    }
    units
}

/// Zotero writes identifiers it has no field for into its Extra field, one `Key: value` per
/// line, which reaches RIS as `N1` and CSL-JSON as `note`. Fill empty identifier fields from
/// them, leaving the note as it is.
fn identifiers_from_note(r: &mut Reference) {
    let Some(note) = r.note.clone() else { return };
    for line in note.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let slot = match k.trim().to_ascii_lowercase().as_str() {
            "pmid" => &mut r.pmid,
            "pmcid" => &mut r.pmcid,
            "doi" => &mut r.doi,
            "arxiv" | "arxiv id" => &mut r.arxiv,
            "citation key" => &mut r.citation_key,
            _ => continue,
        };
        if slot.is_none() {
            *slot = crate::text::non_empty(v);
        }
    }
}

/// "301--310", "301 – 310", "301—10" become "301-310" and "301-10". Other text is kept.
pub fn page_range(p: &str) -> String {
    let p = p.trim();
    let mut out = String::with_capacity(p.len());
    let mut chars = p.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '-' | '\u{2010}'..='\u{2015}' | '\u{2212}') {
            while out.ends_with(' ') {
                out.pop();
            }
            while matches!(
                chars.peek(),
                Some('-' | '\u{2010}'..='\u{2015}' | '\u{2212}' | ' ')
            ) {
                chars.next();
            }
            out.push('-');
        } else {
            out.push(c);
        }
    }
    out
}

/// Finish a freshly read record: normalise it, attach diagnostics to it, and note a missing
/// title.
pub(crate) fn finish(
    r: &mut Reference,
    index: usize,
    line: Option<usize>,
    diags: &mut Vec<Diagnostic>,
) {
    for mut d in normalise(r) {
        d.record = Some(index);
        d.line = d.line.or(line);
        diags.push(d);
    }
    if r.title.is_none() {
        let mut d = Diagnostic::warning("record.no-title", format!("Record {} has no title", r.id))
            .record(index);
        d.line = line;
        diags.push(d);
    }
    if r.kind.is_empty() {
        r.kind = "document".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Severity;
    use crate::model::{Date, Name};
    use crate::{read, write, Format};
    use serde_json::{json, Map};

    #[test]
    fn pages() {
        assert_eq!(page_range("301--310"), "301-310");
        assert_eq!(page_range("301 – 310"), "301-310");
        assert_eq!(page_range("e1234"), "e1234");
        assert_eq!(page_range("12-14, 18"), "12-14, 18");
    }

    #[test]
    fn extra_only_names_survive_normalise_and_csl_round_trip() {
        let mut extra = Map::new();
        extra.insert("x-orcid".into(), json!("0000-0002-1825-0097"));
        let mut r = Reference {
            id: "1".into(),
            kind: "article-journal".into(),
            title: Some("Moths".into()),
            author: vec![
                Name {
                    extra: extra.clone(),
                    ..Name::default()
                },
                Name::default(),
            ],
            editor: vec![Name {
                extra: extra.clone(),
                ..Name::default()
            }],
            ..Reference::default()
        };

        let diags = normalise(&mut r);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(r.author.len(), 1);
        assert_eq!(r.author[0].extra, extra);
        assert_eq!(r.editor.len(), 1);
        assert_eq!(r.editor[0].extra, extra);

        let written = write(std::slice::from_ref(&r), Format::CslJson).unwrap();
        assert!(written.diagnostics.is_empty(), "{:?}", written.diagnostics);
        let back = read(written.text.as_bytes(), Some(Format::CslJson));
        assert!(back.diagnostics.is_empty(), "{:?}", back.diagnostics);
        assert_eq!(back.references.len(), 1);
        assert_eq!(back.references[0].author.len(), 1);
        assert_eq!(back.references[0].author[0].extra, extra);
        assert_eq!(back.references[0].editor.len(), 1);
        assert_eq!(back.references[0].editor[0].extra, extra);
    }

    #[test]
    fn isbn_and_issn_single_and_multi_value_diagnostics() {
        // Single invalid ISBN is kept as written with a warning naming ISBN.
        let mut r = Reference {
            isbn: Some("978-0-306-40615-8".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.isbn.as_deref(), Some("978-0-306-40615-8"));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Severity::Warning);
        assert_eq!(diags[0].code, "id.invalid-isbn");
        assert_eq!(diags[0].field.as_deref(), Some("ISBN"));

        // Mixed valid + invalid multi-value ISBN keeps valid normalised value and reports dropped token.
        let mut r = Reference {
            isbn: Some("0-306-40615-2, 978-0-306-40615-8".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.isbn.as_deref(), Some("9780306406157"));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Severity::Warning);
        assert_eq!(diags[0].code, "id.invalid-isbn");
        assert_eq!(diags[0].field.as_deref(), Some("ISBN"));
        assert!(
            diags[0].message.contains("978-0-306-40615-8"),
            "{}",
            diags[0].message
        );
        // Second pass is idempotent and quiet.
        let before = r.clone();
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r, before);

        // Mixed valid + invalid multi-value ISSN keeps valid value and reports dropped token.
        let mut r = Reference {
            issn: Some("0378-5955; 0378-5954".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.issn.as_deref(), Some("0378-5955"));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Severity::Warning);
        assert_eq!(diags[0].code, "id.invalid-issn");
        assert_eq!(diags[0].field.as_deref(), Some("ISSN"));
        assert!(
            diags[0].message.contains("0378-5954"),
            "{}",
            diags[0].message
        );
        let before = r.clone();
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r, before);

        // Multiple valid ISBNs produce no diagnostic and stay idempotent.
        let mut r = Reference {
            isbn: Some("0-306-40615-2; 0-8044-2957-X".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.isbn.as_deref(), Some("9780306406157 9780804429573"));
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.isbn.as_deref(), Some("9780306406157 9780804429573"));

        // Space-separated valid + invalid ISSNs keep valid value and report dropped token.
        let mut r = Reference {
            issn: Some("0378-5955 0378-5954".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.issn.as_deref(), Some("0378-5955"));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "id.invalid-issn");
        assert_eq!(diags[0].field.as_deref(), Some("ISSN"));
        assert!(diags[0].message.contains("0378-5954"));

        // Space-separated valid ISSNs stay intact and idempotent.
        let mut r = Reference {
            issn: Some("0378-5955 2049-3630".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.issn.as_deref(), Some("0378-5955 2049-3630"));
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.issn.as_deref(), Some("0378-5955 2049-3630"));

        // Single ISSN with parenthetical qualifier is not treated as multi-value.
        let mut r = Reference {
            issn: Some("1234-5679 (Print)".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.issn.as_deref(), Some("1234-5679"));

        // All-invalid multi-value ISBN is kept as written with one warning.
        let mut r = Reference {
            isbn: Some("bad1, bad2".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.isbn.as_deref(), Some("bad1, bad2"));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "id.invalid-isbn");
        assert_eq!(diags[0].field.as_deref(), Some("ISBN"));
    }

    #[test]
    fn control_chars_and_boms_are_reported_per_field_and_idempotent() {
        let mut r = Reference {
            title: Some("Hello\u{0007}World".into()),
            abstract_text: Some("\u{FEFF}First\u{0000}line".into()),
            author: vec![
                Name::literal("\u{0007}"),
                Name::person("Lind\u{FEFF}", None),
            ],
            issued: Some(Date {
                literal: Some("in\u{0001}press".into()),
                ..Date::default()
            }),
            publication_types: vec!["Journal\u{007F}Article".into()],
            keywords: vec!["moths\u{0007}, \u{0007}".into()],
            ..Reference::default()
        };

        let diags = normalise(&mut r);
        assert_eq!(r.title.as_deref(), Some("HelloWorld"));
        assert_eq!(r.abstract_text.as_deref(), Some("Firstline"));
        assert_eq!(r.author.len(), 1);
        assert_eq!(r.author[0].family.as_deref(), Some("Lind"));
        assert_eq!(
            r.issued.as_ref().unwrap().literal.as_deref(),
            Some("inpress")
        );
        assert_eq!(r.publication_types, vec!["JournalArticle"]);
        assert_eq!(r.keywords, vec!["moths"]);

        let has = |sev: Severity, code: &str, field: &str| {
            diags
                .iter()
                .any(|d| d.severity == sev && d.code == code && d.field.as_deref() == Some(field))
        };
        assert!(
            has(Severity::Warning, "text.control-chars", "title"),
            "{diags:?}"
        );
        assert!(
            has(Severity::Warning, "text.control-chars", "abstract"),
            "{diags:?}"
        );
        assert!(has(Severity::Info, "text.bom", "abstract"), "{diags:?}");
        assert!(
            has(Severity::Warning, "text.control-chars", "author"),
            "{diags:?}"
        );
        assert!(has(Severity::Info, "text.bom", "author"), "{diags:?}");
        assert!(
            has(Severity::Warning, "text.control-chars", "issued"),
            "{diags:?}"
        );
        assert!(
            has(
                Severity::Warning,
                "text.control-chars",
                "custom.publication-type"
            ),
            "{diags:?}"
        );
        assert!(
            has(Severity::Warning, "text.control-chars", "keyword"),
            "{diags:?}"
        );

        // Second pass makes no changes and emits no diagnostics.
        let before = r.clone();
        let again = normalise(&mut r);
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(r, before);
    }

    #[test]
    fn control_only_field_becomes_empty_and_is_reported() {
        let mut r = Reference {
            title: Some("\u{0007}\u{0008}".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.title, None);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Severity::Warning);
        assert_eq!(diags[0].code, "text.control-chars");
        assert_eq!(diags[0].field.as_deref(), Some("title"));
        assert!(diags[0].message.contains("empty"), "{}", diags[0].message);
    }

    #[test]
    fn csl_json_escaped_controls_and_bom_are_reported() {
        let json = r#"[{"id":"1","type":"book","title":"A\u0007B\uFEFFC"}]"#;
        let lib = read(json.as_bytes(), Some(Format::CslJson));
        assert_eq!(lib.references[0].title.as_deref(), Some("ABC"));
        assert!(lib.diagnostics.iter().any(|d| {
            d.severity == Severity::Warning
                && d.code == "text.control-chars"
                && d.record == Some(0)
                && d.field.as_deref() == Some("title")
        }));
        assert!(lib.diagnostics.iter().any(|d| {
            d.severity == Severity::Info
                && d.code == "text.bom"
                && d.record == Some(0)
                && d.field.as_deref() == Some("title")
        }));
    }

    #[test]
    fn benign_formatting_normalisation_is_quiet() {
        let mut r = Reference {
            title: Some("  Cafe\u{0301}   moths \n at dusk  ".into()),
            page: Some("301 – 310".into()),
            keywords: vec!["Moths; moths, Dusk".into()],
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(r.title.as_deref(), Some("Café moths at dusk"));
        assert_eq!(r.page.as_deref(), Some("301-310"));
        assert_eq!(r.keywords, vec!["Moths", "Dusk"]);
    }

    #[test]
    fn qualified_and_spaced_multi_ids_keep_all_valid_values() {
        // Space-separated qualified ISSNs keep both values without diagnostics.
        let mut r = Reference {
            issn: Some("1234-5679 (Print) 2345-6787 (Online)".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.issn.as_deref(), Some("1234-5679 2345-6787"));
        let before = r.clone();
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r, before);

        // Newline-separated qualified ISSNs keep both values without diagnostics.
        let mut r = Reference {
            issn: Some("1234-5679 (Print)\n2345-6787 (Online)".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.issn.as_deref(), Some("1234-5679 2345-6787"));

        // Space-separated qualified ISBNs keep both values without diagnostics.
        let mut r = Reference {
            isbn: Some("978-0-306-40615-7 (pbk.) 0-8044-2957-X (hardback)".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.isbn.as_deref(), Some("9780306406157 9780804429573"));
        let before = r.clone();
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r, before);

        // Single spaced ISBN stays intact without diagnostics.
        let mut r = Reference {
            isbn: Some("978 0 306 40615 7".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.isbn.as_deref(), Some("9780306406157"));

        // Spaced ISBN alongside another ISBN keeps both without diagnostics.
        let mut r = Reference {
            isbn: Some("978 0 306 40615 7 0-8044-2957-X".into()),
            ..Reference::default()
        };
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r.isbn.as_deref(), Some("9780306406157 9780804429573"));
        let before = r.clone();
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r, before);

        // Mixed valid and invalid qualified ISSNs keep the valid one and warn on the bad one.
        let mut r = Reference {
            issn: Some("1234-5679 (Print) 2345-6780 (Online)".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.issn.as_deref(), Some("1234-5679"));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "id.invalid-issn");
        assert_eq!(diags[0].field.as_deref(), Some("ISSN"));
        assert!(
            diags[0].message.contains("2345-6780"),
            "{}",
            diags[0].message
        );
        let before = r.clone();
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r, before);

        // Mixed valid and invalid qualified ISBNs keep the valid one and warn on the bad one.
        let mut r = Reference {
            isbn: Some("978-0-306-40615-7 (pbk.) 978-0-306-40615-8 (hardback)".into()),
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.isbn.as_deref(), Some("9780306406157"));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "id.invalid-isbn");
        assert_eq!(diags[0].field.as_deref(), Some("ISBN"));
        assert!(
            diags[0].message.contains("978-0-306-40615-8"),
            "{}",
            diags[0].message
        );
        let before = r.clone();
        assert!(normalise(&mut r).is_empty());
        assert_eq!(r, before);
    }

    #[test]
    fn partial_names_survive_normalise_and_csl_round_trip() {
        let json =
            r#"[{"id":"1","type":"book","title":"T","author":[{"family":" ","suffix":"Jr."}]}]"#;
        let lib = read(json.as_bytes(), Some(Format::CslJson));
        assert!(lib.diagnostics.is_empty(), "{:?}", lib.diagnostics);
        assert_eq!(lib.references[0].author.len(), 1);
        assert_eq!(lib.references[0].author[0].family, None);
        assert_eq!(lib.references[0].author[0].suffix.as_deref(), Some("Jr."));

        let written = write(&lib.references, Format::CslJson).unwrap();
        assert!(written.diagnostics.is_empty(), "{:?}", written.diagnostics);
        let back = read(written.text.as_bytes(), Some(Format::CslJson));
        assert!(back.diagnostics.is_empty(), "{:?}", back.diagnostics);
        assert_eq!(back.references[0].author.len(), 1);
        assert_eq!(back.references[0].author[0].suffix.as_deref(), Some("Jr."));

        let mut r = Reference {
            id: "2".into(),
            kind: "book".into(),
            title: Some("T".into()),
            author: vec![
                Name {
                    particle: Some("van".into()),
                    ..Name::default()
                },
                Name {
                    dropping_particle: Some("de".into()),
                    ..Name::default()
                },
                Name {
                    suffix: Some("Jr.".into()),
                    ..Name::default()
                },
            ],
            ..Reference::default()
        };
        let diags = normalise(&mut r);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(r.author.len(), 3);
        assert_eq!(r.author[0].particle.as_deref(), Some("van"));
        assert_eq!(r.author[1].dropping_particle.as_deref(), Some("de"));
        assert_eq!(r.author[2].suffix.as_deref(), Some("Jr."));

        let written = write(std::slice::from_ref(&r), Format::CslJson).unwrap();
        assert!(written.diagnostics.is_empty(), "{:?}", written.diagnostics);
        let back = read(written.text.as_bytes(), Some(Format::CslJson));
        assert!(back.diagnostics.is_empty(), "{:?}", back.diagnostics);
        assert_eq!(back.references[0].author, r.author);
    }

    #[test]
    fn csl_json_keyword_controls_and_bom_are_reported() {
        let json = r#"[{"id":"1","type":"book","title":"T","keyword":["A\u0007B","\uFEFF"]}]"#;
        let lib = read(json.as_bytes(), Some(Format::CslJson));
        assert_eq!(lib.references[0].keywords, vec!["AB"]);
        assert!(
            lib.diagnostics.iter().any(|d| {
                d.severity == Severity::Warning
                    && d.code == "text.control-chars"
                    && d.record == Some(0)
                    && d.field.as_deref() == Some("keyword")
            }),
            "{:?}",
            lib.diagnostics
        );
        assert!(
            lib.diagnostics.iter().any(|d| {
                d.severity == Severity::Info
                    && d.code == "text.bom"
                    && d.record == Some(0)
                    && d.field.as_deref() == Some("keyword")
            }),
            "{:?}",
            lib.diagnostics
        );
    }

    #[test]
    fn bibtex_controls_are_reported_per_field() {
        let bib = "@book{x,title={A\x07B},abstract={C\x07D},author={E\x07F}}";
        let lib = read(bib.as_bytes(), Some(Format::Bibtex));
        assert_eq!(lib.references[0].title.as_deref(), Some("AB"));
        assert_eq!(lib.references[0].abstract_text.as_deref(), Some("CD"));
        assert_eq!(lib.references[0].author.len(), 1);
        assert_eq!(lib.references[0].author[0].family.as_deref(), Some("EF"));
        for field in ["title", "abstract", "author"] {
            assert!(
                lib.diagnostics.iter().any(|d| {
                    d.severity == Severity::Warning
                        && d.code == "text.control-chars"
                        && d.record == Some(0)
                        && d.field.as_deref() == Some(field)
                }),
                "missing diagnostic for {field}: {:?}",
                lib.diagnostics
            );
        }
    }

    #[test]
    fn attached_prefix_spaced_isbn_and_unmatched_parens_stay_fast() {
        for input in [
            "ISBN:978 0 306 40615 7; 0-8044-2957-X",
            "ISBN:978 0 306 40615 7 0-8044-2957-X",
            "isbn-13:978 0 306 40615 7 (pbk.) 0-8044-2957-X (hardback)",
        ] {
            let mut r = Reference {
                isbn: Some(input.into()),
                ..Default::default()
            };
            let diags = normalise(&mut r);
            assert_eq!(
                r.isbn.as_deref(),
                Some("9780306406157 9780804429573"),
                "{input}"
            );
            assert!(diags.is_empty(), "{input}: {diags:?}");
        }

        let start = std::time::Instant::now();
        let mut r = Reference {
            issn: Some(format!("1234-5679 {}", "(".repeat(16_000))),
            ..Default::default()
        };
        let diags = normalise(&mut r);
        assert_eq!(r.issn.as_deref(), Some("1234-5679"));
        assert!(!diags.is_empty());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "unmatched '(' scan took {:?}",
            start.elapsed()
        );
    }
}
