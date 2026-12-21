//! A letter as one self-contained, accessible HTML page.
//!
//! `maud` escapes every interpolated value, so a customer called
//! `<script>alert(1)</script>` is printed, not run. The page has a language and one `h1`.

use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::view::{self, LetterView, OperatorView, RecipientView};
use telco_core::document::Letter;

const CSS: &str = r#"
:root{--ink:#16191d;--muted:#5a6470;--line:#dfe3e8;--paper:#fff;--soft:#f4f6f8;--raise:#fff;--accent-soft:color-mix(in srgb,var(--accent) 12%,var(--paper));--font:system-ui,-apple-system,"Segoe UI",Roboto,"Helvetica Neue",sans-serif;--mono:ui-monospace,"SF Mono",Menlo,Consolas,monospace;color-scheme:light dark}
@media (prefers-color-scheme:dark){:root{--ink:#e8ebee;--muted:#a2acb7;--line:#343c46;--paper:#111417;--soft:#1a1f24;--raise:#1d2329}}
*{box-sizing:border-box}
body{margin:0;background:var(--soft);color:var(--ink);font:17px/1.5 var(--font);font-variant-numeric:tabular-nums}
main{max-width:46rem;margin:1rem auto 3rem;background:var(--paper);border:1px solid var(--line);border-radius:14px;overflow:hidden}
main>section,main>header,main>footer{padding:1.25rem 1.5rem}
header.top{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:baseline;gap:.25rem 1rem;border-bottom:1px solid var(--line);border-top:4px solid var(--accent)}
header.top b{color:var(--accent);font-size:1.05rem}
header.top span{color:var(--muted);font-size:.875rem;font-family:var(--mono)}
.box{padding:1rem 1.1rem;background:var(--accent-soft);border-radius:10px}
.box p{margin:0}
section .box{margin:1rem 0}
h1{font-size:1.4rem;line-height:1.25;margin:.25rem 0 .75rem}
.next{color:var(--muted)}
address{font-style:normal}
dl{display:grid;grid-template-columns:auto 1fr;gap:.2rem 1rem;margin:0}
dt{color:var(--muted)} dd{margin:0}
footer{border-top:1px solid var(--line);color:var(--muted);font-size:.8125rem}
footer p{margin:.15rem 0}
@media (max-width:34rem){main{margin:0;border-radius:0;border-left:0;border-right:0}}
@media print{body{background:#fff;font-size:11pt}main{border:none;max-width:none;margin:0}}
"#;

fn page(title: &str, operator: &OperatorView, body: &Markup) -> String {
    html! {
        (DOCTYPE)
        html lang="de" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                // The accents are computed #rrggbb; nothing else enters the style sheet.
                style {
                    (PreEscaped(format!(
                        ":root{{--accent:{}}}@media (prefers-color-scheme:dark){{:root{{--accent:{}}}}}",
                        operator.accent, operator.accent_dark
                    )))
                    (PreEscaped(CSS))
                }
            }
            body { main { (body) } }
        }
    }
    .into_string()
}

fn sender(i: &OperatorView) -> Markup {
    html! {
        header.top {
            b { (i.name) }
            span { (i.address) }
        }
    }
}

fn address(r: &RecipientView) -> Markup {
    html! {
        address.recipient {
            (r.name) br;
            @for line in &r.lines { (line) br; }
        }
    }
}

fn footer(i: &OperatorView) -> Markup {
    html! {
        footer {
            p { (i.name) " · " (i.address) }
            p { @for (label, value) in &i.contact { (label) " " (value) " · " } }
            @for line in &i.legal { p { (line) } }
        }
    }
}

/// A letter as an HTML page.
pub fn letter(l: &Letter) -> String {
    let v = view::letter(l);
    page(&v.title, &v.operator, &letter_body(&v))
}

fn letter_body(v: &LetterView) -> Markup {
    html! {
        (sender(&v.operator))
        section {
            (address(&v.recipient))
            p.next { (v.date) }
        }
        section {
            h1 { (v.subject) }
            p { (v.greeting) }
            aside.box { p { strong { (v.opening) } } }
            @if !v.facts.is_empty() {
                dl { @for (label, value) in &v.facts { dt { (label) } dd { (value) } } }
            }
            @for p in &v.paragraphs { p { (p) } }
            p { (v.closing) br; (v.operator.name) }
        }
        (footer(&v.operator))
    }
}
