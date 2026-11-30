// The bill and the letter, typeset from the print view in /view.json.
//
// Every value arrives as data: the harness calls `bill(json(..))` or `letter(..)`, and
// nothing in the view is ever evaluated as markup. Strings are placed, never formatted.

#let ink = rgb("#1b1f24")
#let muted = rgb("#5b6470")
#let rule = rgb("#d9dee4")
#let soft = rgb("#f3f6f9")

#let frame(d, body) = {
  set document(title: d.title, author: d.issuer.name)
  set text(lang: "de", region: "DE", font: "Libertinus Serif", size: 9.5pt, fill: ink)
  set page(
    paper: "a4",
    margin: (top: 1.6cm, bottom: 2.6cm, left: 2.5cm, right: 2cm),
    footer: context {
      set text(size: 7.5pt, fill: muted)
      line(length: 100%, stroke: 0.5pt + rule)
      grid(
        columns: (1fr, auto),
        [#d.issuer.name · #d.issuer.address \
          #d.issuer.contact.map(c => c.at(0) + " " + c.at(1)).join(" · ") \
          #d.issuer.legal.join(" · ")],
        align(right + bottom)[Seite #counter(page).display("1 von 1", both: true)],
      )
    },
  )
  set heading(numbering: none)
  show heading.where(level: 1): set text(size: 15pt)
  show heading.where(level: 2): it => block(above: 1.2em, below: 0.5em, text(size: 11pt, it.body))
  set list(spacing: 0.5em)
  body
}

#let sender(d) = {
  let accent = rgb(d.issuer.accent)
  grid(
    columns: (1fr, auto),
    [#text(size: 13pt, weight: "bold", fill: accent)[#d.issuer.name] \
      #text(size: 8pt, fill: muted)[#d.issuer.address]],
    align(right, text(size: 8pt, fill: muted)[
      #for c in d.issuer.contact [#c.at(0): #c.at(1) \ ]
    ]),
  )
  line(length: 100%, stroke: 1.5pt + accent)
}

#let recipient(d) = [
  #text(size: 7pt, fill: muted)[#d.issuer.name · #d.issuer.address] \
  #d.recipient.name \
  #d.recipient.lines.join(linebreak())
]

#let pairs(items) = grid(
  columns: 2,
  column-gutter: 10pt,
  row-gutter: 4pt,
  ..items.map(p => (text(fill: muted, p.at(0)), p.at(1))).flatten(),
)

#let bill(d) = frame(d, {
  let accent = rgb(d.issuer.accent)
  sender(d)
  v(0.5cm)
  grid(columns: (1fr, auto), gutter: 1cm, recipient(d), pairs(d.meta))
  v(0.4cm)
  heading(level: 1, d.headline)
  text(size: 12pt)[#d.gross_label: #text(weight: "bold", fill: accent, d.gross)]
  // Page one, as on screen: the one thing to do, and what the next bill will probably be.
  let hero = d.page.hero
  let action = if hero.when != none { hero.action.replace("{when}", hero.when) } else { hero.action }
  let next = if d.page.first != none and d.page.first.next != none { d.page.first.next } else { d.page.next }
  par(text(size: 9.5pt, [#action #if next != none { text(fill: muted, next) }]))
  if d.diff != none {
    block(fill: soft, inset: 8pt, radius: 3pt, width: 100%, stroke: (left: 2pt + accent), d.diff)
  }
  for g in d.groups {
    heading(level: 2, g.product)
    table(
      columns: (1fr, auto, auto, auto),
      stroke: (x, y) => (bottom: 0.5pt + rule),
      inset: (x: 4pt, y: 4pt),
      align: (x, y) => if x >= 2 { right } else { left },
      table.header([*Leistung*], [*Zeitraum*], [*USt*], [*Betrag*]),
      ..g.rows.map(r => (
        [#r.label #if r.why != "" [\ #text(size: 7pt, fill: muted, r.why)]],
        r.period,
        r.rate,
        r.amount,
      )).flatten(),
    )
  }
  heading(level: 2)[Summe]
  table(
    columns: (1fr, auto),
    stroke: none,
    inset: (x: 4pt, y: 3pt),
    align: (left, right),
    table.header([*Position*], [*Betrag*]),
    ..d.totals.flatten(),
    table.hline(stroke: 0.8pt + ink),
    [*#d.gross_label*], [*#d.gross*],
  )
  if d.data_volumes.len() > 0 {
    heading(level: 2)[Datenverbrauch im abgerechneten Zeitraum]
    for (label, details) in d.data_volumes {
      heading(level: 3, label)
      par(details)
    }
  }
  if d.payment != none {
    let p = d.payment
    heading(level: 2, p.title)
    if p.girocode != none {
      grid(
        columns: (1fr, 2.8cm),
        gutter: 14pt,
        [#p.text #v(6pt) #pairs(p.facts)],
        [#image("/girocode.svg", width: 2.6cm, alt: p.girocode_alt) #align(center, text(size: 7pt, fill: muted)[GiroCode])],
      )
    } else [
      #p.text
      #if p.facts.len() > 0 { v(6pt); pairs(p.facts) }
    ]
  }
  if "verification" in d {
    heading(level: 2)[Rechnung nachrechnen]
    grid(columns: (1fr, 2.8cm), gutter: 14pt,
      [#link(d.verification.url)[Rechnung im Kundenkonto prüfen]],
      image(bytes(d.verification.svg), format: "svg", width: 2.6cm, alt: "QR-Code zur Rechnung im Kundenkonto"),
    )
  }
  let objection = [#heading(level: 2)[Einwendungen] #d.objection]
  if d.contracts.len() > 0 {
    grid(
      columns: (1fr, 1fr),
      gutter: 16pt,
      [#heading(level: 2, d.contract_title) #for c in d.contracts { list(..c) }],
      objection,
    )
  } else { objection }
})

#let letter(d) = frame(d, {
  let accent = rgb(d.issuer.accent)
  sender(d)
  v(1cm)
  grid(columns: (1fr, auto), gutter: 1cm, recipient(d), text(fill: muted, d.date))
  v(1.2cm)
  heading(level: 1, d.subject)
  v(4pt)
  d.greeting
  block(fill: soft, inset: 8pt, radius: 3pt, width: 100%, stroke: (left: 2pt + accent), strong(d.opening))
  pairs(d.facts)
  for p in d.paragraphs { par(p) }
  v(8pt)
  [#d.closing \ #d.issuer.name]
})
