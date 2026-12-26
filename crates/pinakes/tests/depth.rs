//! Deeply nested input reaches no reader as unbounded recursion. Every test runs on a
//! thread with a small stack, so a recursive descent over the nesting would overflow it.
//!
//! Where a reader stops at a depth limit it says so, and keeps the text.

use pinakes::{read, Format, Library};

/// Nesting this deep in every test. With a recursive step per level, even a small frame would
/// need far more than the stack `small_stack` gives.
const N: usize = 5_000;

fn small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// A value that nests braces, CSL HTML and LaTeX commands `N` deep.
fn deep_text() -> String {
    let mut s = String::new();
    s += &"{".repeat(N);
    s += &"<i>".repeat(N);
    s += &"\\textit{".repeat(N);
    s += "T";
    s += &"}".repeat(N);
    s += &"</i>".repeat(N);
    s += &"}".repeat(N);
    s
}

/// Read `text` as `format`: one record, and nothing that panics or overflows. Then run `check`
/// on what was read.
fn reads_one(format: Format, text: String, check: impl FnOnce(&Library) + Send + 'static) {
    small_stack(move || {
        let lib = read(text.as_bytes(), Some(format));
        assert_eq!(lib.references.len(), 1, "{format}: {:?}", lib.diagnostics);
        assert!(lib.references[0].title.is_some(), "{format}");
        check(&lib);
    });
}

#[test]
fn bibtex() {
    reads_one(
        Format::Bibtex,
        format!("@article{{k,\n  title={{{}}}}}\n", deep_text()),
        |lib| {
            let d: Vec<_> = lib
                .diagnostics
                .iter()
                .filter(|d| d.code == "bibtex.too-deep")
                .collect();
            assert_eq!(d.len(), 1, "{:?}", lib.diagnostics);
            assert_eq!(d[0].field.as_deref(), Some("title"));
            assert_eq!(d[0].line, Some(2));
            assert_eq!(d[0].record, Some(0));
            // The part beyond the limit is kept as it was written, unconverted.
            let title = lib.references[0].title.as_deref().unwrap();
            assert!(title.contains("\\textit{\\textit{T}}"), "{}", &title[..200]);
        },
    );
    // Unbalanced: every group opened and none closed.
    small_stack(|| {
        let text = format!("@article{{k,title={}\n", "{\\textit{".repeat(N));
        let lib = read(text.as_bytes(), Some(Format::Bibtex));
        assert!(!lib.diagnostics.is_empty());
    });
}

#[test]
fn pubmed_xml() {
    let title = format!("{}T{}", "<i>".repeat(N), "</i>".repeat(N));
    let unknown = format!("{}{}", "<x>".repeat(N), "</x>".repeat(N));
    reads_one(
        Format::PubmedXml,
        format!(
            "<PubmedArticleSet><PubmedArticle><MedlineCitation><PMID>1</PMID><Article>\
             <ArticleTitle>{title}</ArticleTitle>{unknown}</Article></MedlineCitation>\
             </PubmedArticle></PubmedArticleSet>"
        ),
        |lib| {
            assert!(
                lib.diagnostics.iter().any(|d| d.code == "xml.too-deep"),
                "{:?}",
                lib.diagnostics
            );
            // Markup down to the limit is kept, and the text inside the deeper tags.
            let title = lib.references[0].title.as_deref().unwrap();
            assert!(
                title.starts_with("<i><i>") && title.contains("<i>T</i>"),
                "{title}"
            );
        },
    );
}
