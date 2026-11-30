//! The bill and the letters as one self-contained, accessible HTML page.
//!
//! `maud` escapes every interpolated value, so a customer called
//! `<script>alert(1)</script>` is printed, not run. The page has a language, one `h1`,
//! tables with captions and header cells, and „Warum?" as a native disclosure.

use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::qr;
use crate::view::{self, IssuerView, LetterView, PrintView, RecipientView};
use telco_core::document::{BillDocument, Letter};

const CSS: &str = r#"
:root{--ink:#16191d;--muted:#5a6470;--line:#dfe3e8;--paper:#fff;--soft:#f4f6f8;--raise:#fff;--accent-soft:color-mix(in srgb,var(--accent) 12%,var(--paper));--plus:#8a4b0a;--minus:#0a6b4f;--font:system-ui,-apple-system,"Segoe UI",Roboto,"Helvetica Neue",sans-serif;--mono:ui-monospace,"SF Mono",Menlo,Consolas,monospace;color-scheme:light dark}
@media (prefers-color-scheme:dark){:root{--ink:#e8ebee;--muted:#a2acb7;--line:#343c46;--paper:#111417;--soft:#1a1f24;--raise:#1d2329;--plus:#e0a565;--minus:#63c7a6}}
*{box-sizing:border-box}
body{margin:0;background:var(--soft);color:var(--ink);font:17px/1.5 var(--font);font-variant-numeric:tabular-nums}
main{max-width:46rem;margin:1rem auto 3rem;background:var(--paper);border:1px solid var(--line);border-radius:14px;overflow:hidden}
main>section,main>header,main>footer,main>.parties{padding:1.25rem 1.5rem}
header.top{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:baseline;gap:.25rem 1rem;border-bottom:1px solid var(--line);border-top:4px solid var(--accent)}
header.top b{color:var(--accent);font-size:1.05rem}
header.top span{color:var(--muted);font-size:.875rem;font-family:var(--mono)}
.hero{padding-top:1.75rem!important}
.hero p{margin:0}
.eyebrow{color:var(--muted);font-size:.95rem}
.kind{font-weight:600;margin-top:.15rem!important}
h1.amount{font-size:3.25rem;line-height:1.05;font-weight:700;letter-spacing:-.02em;margin:.1rem 0 .35rem}
.action{font-size:1.2rem}
.action strong{color:var(--accent)}
.links{display:flex;flex-wrap:wrap;gap:.5rem;margin-top:1rem}
.links a{font-size:.875rem;color:var(--accent);text-decoration:none;border:1px solid var(--line);border-radius:999px;padding:.3rem .8rem;background:var(--raise)}
a:focus-visible,summary:focus-visible{outline:2px solid var(--accent);outline-offset:2px}
.preview{background:repeating-linear-gradient(-45deg,var(--accent-soft) 0 12px,var(--paper) 12px 24px)}
.box{margin:0 1.5rem;padding:1rem 1.1rem;background:var(--accent-soft);border-radius:10px}
.box h2{margin:0 0 .35rem;font-size:1rem}
.box p{margin:.25rem 0 0}
section .box{margin:1rem 0}
h1{font-size:1.4rem;line-height:1.25;margin:.25rem 0 .75rem}
.chips{display:flex;flex-wrap:wrap;gap:.4rem;margin:.6rem 0 0;padding:0;list-style:none}
.chips li{background:var(--paper);border-radius:8px;padding:.25rem .6rem;font-size:.875rem}
.next{color:var(--muted)}
.parties{display:grid;grid-template-columns:1fr auto;gap:1.5rem;border-top:1px solid var(--line);font-size:.9rem}
address{font-style:normal}
dl{display:grid;grid-template-columns:auto 1fr;gap:.2rem 1rem;margin:0}
dt{color:var(--muted)} dd{margin:0}
h2{font-size:1rem;margin:0 0 .6rem}
table{width:100%;border-collapse:collapse}
.lines{table-layout:fixed}.lines thead .when{width:11.5rem}.lines thead .num{width:3rem}.lines thead .num:last-child{width:6rem}
caption{position:absolute;left:-999em}
th,td{text-align:left;vertical-align:top;padding:.6rem 0;border-bottom:1px solid var(--line);font-weight:400}
thead th{color:var(--muted);font-size:.8125rem;padding:.2rem 0}
.num{text-align:right;white-space:nowrap;padding-left:1rem}
.when{color:var(--muted);font-size:.875rem;white-space:nowrap;padding-left:1rem}
details{margin-top:.2rem}
summary{color:var(--accent);font-size:.875rem;cursor:pointer;width:max-content}
.why{position:relative;z-index:1;margin:.5rem 0 .2rem;padding:.75rem .9rem;background:var(--soft);border-radius:8px;font-size:.9rem;font-weight:400;width:min(34rem,calc(100vw - 3.5rem))}
.why p{margin:0}
.strip{display:grid;grid-auto-flow:column;grid-auto-columns:1fr;gap:2px;margin:.5rem 0 .2rem}
.strip i{height:14px;border-radius:2px;background:var(--line)}
.strip i.on{background:var(--accent)}
.cap{display:flex;justify-content:space-between;color:var(--muted);font-size:.75rem}
.sum td,.sum th{border:none;padding:.15rem 0;color:var(--muted);font-size:.9rem}
.sum tr.total th,.sum tr.total td{color:var(--ink);font-weight:700;font-size:1.05rem;border-top:2px solid var(--ink);padding-top:.5rem}
.diff{margin:0 0 .75rem}
.fall{display:grid;gap:.45rem}
.fall div{display:grid;grid-template-columns:11.5rem 1fr 6rem;align-items:center;gap:.6rem;font-size:.9rem}
.fall .bar{height:18px;border-radius:4px;background:var(--line);position:relative}
.fall .bar b{position:absolute;top:0;bottom:0;border-radius:4px}
.fall .base .bar b{background:var(--muted)}
.fall .up .bar b{background:var(--plus)}
.fall .down .bar b{background:var(--minus)}
.fall .end .bar b{background:var(--accent)}
.fall .v{text-align:right;white-space:nowrap}
.pay{display:grid;grid-template-columns:1fr 8.5rem;gap:1.25rem;align-items:start}
.pay p{margin:0 0 .5rem}
.pay figure{margin:0;background:#fff;border-radius:8px;padding:.5rem;text-align:center;color:#5a6470;font-size:.75rem;border:1px solid var(--line)}
.pay figure svg{width:100%;display:block}
.term{margin:.9rem 0 .8rem}
.term .track{position:relative;height:8px;border-radius:4px;background:var(--line)}
.term .track .done{position:absolute;left:0;top:0;bottom:0;border-radius:4px;background:var(--accent)}
.term .track i{position:absolute;top:-4px;width:3px;height:16px;border-radius:2px;background:var(--muted);transform:translateX(-50%)}
.term .track i.key{background:var(--accent)}
.term .call{position:relative;height:2.75rem;margin-top:.45rem}
.term .call span{position:absolute;top:0;white-space:nowrap;font-size:.8125rem;color:var(--muted);border-left:2px solid var(--accent);padding-left:.4rem}
.term .call span.end{transform:translateX(-100%);border-left:none;border-right:2px solid var(--accent);padding:0 .4rem 0 0;text-align:right}
.term .call b{display:block;color:var(--accent);font-size:.9rem}
.term ol{display:flex;justify-content:space-between;gap:1rem;list-style:none;margin:.4rem 0 0;padding:0;font-size:.8125rem;color:var(--muted)}
.term ol b{display:block;color:var(--ink);font-size:.9rem}
.term ol li:last-child{text-align:right}
ul.plain{padding-left:1.25rem;margin:.25rem 0;color:var(--muted);font-size:.9rem}
footer{border-top:1px solid var(--line);color:var(--muted);font-size:.8125rem}
footer p{margin:.15rem 0}
hr{border:none;border-top:1px solid var(--line);margin:0}
@media (max-width:34rem){.pay figure{max-width:10rem}main{margin:0;border-radius:0;border-left:0;border-right:0}.pay,.parties{grid-template-columns:1fr}.fall div{grid-template-columns:1fr 5rem}.fall .bar{grid-column:1/-1;order:3}.when{display:none}h1.amount{font-size:2.6rem}}
@media print{body{background:#fff;font-size:11pt}main{border:none;max-width:none;margin:0}details{display:block}.links{display:none}}
"#;

fn page(title: &str, accent: &str, body: &Markup) -> String {
    html! {
        (DOCTYPE)
        html lang="de" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                // The accent is a validated #rrggbb; nothing else enters the style sheet.
                style { (PreEscaped(format!(":root{{--accent:{accent}}}"))) (PreEscaped(CSS)) }
            }
            body { main { (body) } }
        }
    }
    .into_string()
}

fn sender(i: &IssuerView) -> Markup {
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

fn footer(i: &IssuerView) -> Markup {
    html! {
        footer {
            p { (i.name) " · " (i.address) }
            p { @for (label, value) in &i.contact { (label) " " (value) " · " } }
            @for line in &i.legal { p { (line) } }
        }
    }
}

/// The bill as an HTML page.
pub fn bill(doc: &BillDocument) -> String {
    let v = view::bill(doc);
    page(&v.title, &v.issuer.accent, &bill_body(&v))
}

/// The open month as the bill page, marked „Vorschau": no number, no payment request.
pub fn preview(doc: &BillDocument) -> String {
    let v = view::preview(doc);
    page(&v.title, &v.issuer.accent, &bill_body(&v))
}

fn hero(v: &PrintView) -> Markup {
    let h = &v.page.hero;
    let (before, after) = h
        .action
        .split_once("{when}")
        .unwrap_or((h.action.as_str(), ""));
    html! {
        section.hero.preview[v.page.preview] aria-labelledby="betrag" {
            p.eyebrow { (h.eyebrow) }
            p.kind { (v.headline) }
            h1.amount #betrag { (h.amount) }
            p.action {
                (before)
                @if let Some(w) = &h.when { strong { (w) } }
                (after)
            }
            @if !v.page.preview {
                nav.links aria-label="Schnellzugriff" {
                    @if v.payment.is_some() { a href="#zahlung" { "Zahlungsdaten" } }
                    @if let Some(c) = &v.page.calendar {
                        a href=(c.href) download=(c.file) { (c.label) }
                    }
                    a href="#einwendungen" { "Stimmt etwas nicht?" }
                }
            }
        }
    }
}

fn strip(s: &crate::page::Strip) -> Markup {
    html! {
        div.strip role="img" aria-label=(s.label) {
            @for on in &s.days { @if *on { i.on {} } @else { i {} } }
        }
        div.cap aria-hidden="true" { span { (s.caps[0]) } span { (s.caps[1]) } span { (s.caps[2]) } }
    }
}

fn waterfall(v: &PrintView) -> Markup {
    html! {
        @if !v.page.waterfall.is_empty() {
            div.fall role="img" aria-label=(v.diff.clone().unwrap_or_default()) {
                @for b in &v.page.waterfall {
                    div class=(b.kind) aria-hidden="true" {
                        span { (b.label) }
                        span.bar { b style=(format!("left:{};width:{}", b.left, b.width)) {} }
                        span.v { (b.value) }
                    }
                }
            }
        }
    }
}

fn timeline(t: &crate::page::Timeline) -> Markup {
    let ends: Vec<&crate::page::Point> = t.points.iter().filter(|p| !p.key).collect();
    html! {
        div.term role="img" aria-label=(t.label) {
            div.track aria-hidden="true" {
                span.done style=(format!("width:{}", t.done)) {}
                @for p in &t.points { i.key[p.key] style=(format!("left:{}", p.at)) {} }
            }
            @for p in t.points.iter().filter(|p| p.key) {
                // The point that asks for action is labelled where it is, not where it fits.
                div.call aria-hidden="true" {
                    span.end[p.late] style=(format!("left:{}", p.at)) { b { (p.date) } (p.label) }
                }
            }
            ol aria-hidden="true" {
                @for p in ends { li { b { (p.date) } (p.label) } }
            }
        }
    }
}

fn groups(v: &PrintView) -> Markup {
    html! {
        @for g in &v.groups {
            section {
                h2 { (g.product) }
                table.lines {
                    caption { "Positionen " (g.product) }
                    thead { tr {
                        th scope="col" { "Leistung" }
                        th scope="col" class="when" { "Zeitraum" }
                        th scope="col" class="num" { "USt" }
                        th scope="col" class="num" { "Betrag" }
                    } }
                    tbody {
                        @for (n, r) in g.rows.iter().enumerate() {
                            tr {
                                th scope="row" {
                                    (r.label)
                                    @if !r.why.is_empty() {
                                        details open[v.page.first.is_some() && n == 0 && r.strip.is_some()] {
                                            summary { "Warum?" }
                                            div.why {
                                                p { (r.why) }
                                                @if let Some(s) = &r.strip { (strip(s)) }
                                            }
                                        }
                                    }
                                }
                                td.when { (r.period) }
                                td.num { (r.rate) }
                                td.num { (r.amount) }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn payment(v: &PrintView) -> Markup {
    html! {
        @if let Some(p) = &v.payment {
            hr;
            section #zahlung aria-labelledby="zahlung-h" {
                h2 #zahlung-h { (p.title) }
                div.pay {
                    div {
                        p { (p.text) }
                        @if !p.facts.is_empty() {
                            dl { @for (label, value) in &p.facts { dt { (label) } dd { (value) } } }
                        }
                    }
                    @if let (Some(code), Some(alt)) = (&p.girocode, &p.girocode_alt) {
                        @if let Some(svg) = qr::svg(code) {
                            // The code is the image; the figure keeps its caption (a figure
                            // with a figcaption may not take role=img).
                            figure {
                                div role="img" aria-label=(alt) { (PreEscaped(svg)) }
                                figcaption { "GiroCode" }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn bill_body(v: &PrintView) -> Markup {
    html! {
        header.top {
            b { (v.issuer.name) }
            span { (v.title) @if !v.number.is_empty() { " · " (v.meta.iter().find(|(l, _)| l == "Datum").map(|(_, d)| d.as_str()).unwrap_or_default()) } }
        }
        (hero(v))
        @if let Some(f) = &v.page.first {
            aside.box aria-labelledby="erste" {
                h2 #erste { (f.title) }
                @if !f.chips.is_empty() { ul.chips { @for c in &f.chips { li { (c) } } } }
                @if let Some(n) = &f.next { p { (n) } }
            }
        }
        @if let Some(n) = &v.page.next { section { p.next { (n) } } }
        @if let Some(d) = &v.diff {
            section aria-labelledby="anders" {
                h2 #anders { "Was sich geändert hat" }
                p.diff { (d) }
                (waterfall(v))
            }
        }
        (groups(v))
        section aria-labelledby="summe" {
            h2 #summe { "Summe" }
            table.sum {
                caption { "Umsatzsteuer und Rechnungsbetrag" }
                tbody {
                    @for (label, value) in &v.totals { tr { th scope="row" { (label) } td.num { (value) } } }
                    tr.total { th scope="row" { (v.gross_label) } td.num { (v.gross) } }
                }
            }
        }
        @if !v.data_volumes.is_empty() {
            section aria-labelledby="datenvolumen" {
                h2 #datenvolumen { "Datenverbrauch im abgerechneten Zeitraum" }
                @for (label,details) in &v.data_volumes {
                    h3 { (label) } p { (details) }
                }
            }
        }
        (payment(v))
        @if !v.contracts.is_empty() {
            hr;
            section aria-labelledby="vertrag" {
                h2 #vertrag { (v.contract_title) }
                @for t in &v.page.timelines { (timeline(t)) }
                @for c in &v.contracts { ul.plain { @for line in c { li { (line) } } } }
            }
        }
        hr;
        section #einwendungen aria-labelledby="einwendungen-h" {
            h2 #einwendungen-h { "Stimmt etwas nicht?" }
            p { (v.objection) }
        }
        div.parties {
            (address(&v.recipient))
            dl { @for (label, value) in &v.meta { dt { (label) } dd { (value) } } }
        }
        (footer(&v.issuer))
    }
}

/// A letter as an HTML page.
pub fn letter(l: &Letter) -> String {
    let v = view::letter(l);
    page(&v.title, &v.issuer.accent, &letter_body(&v))
}

fn letter_body(v: &LetterView) -> Markup {
    html! {
        (sender(&v.issuer))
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
            p { (v.closing) br; (v.issuer.name) }
        }
        (footer(&v.issuer))
    }
}
