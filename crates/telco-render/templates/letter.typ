// The letter, typeset from the print view in /view.json.
//
// Every value arrives as data: the harness calls `letter(json(..))`, and nothing in the
// view is ever evaluated as markup. Strings are placed, never formatted.

#let ink = rgb("#1b1f24")
#let muted = rgb("#5b6470")
#let rule = rgb("#d9dee4")
#let soft = rgb("#f3f6f9")

#let frame(d, body) = {
  set document(title: d.title, author: d.operator.name)
  set text(lang: "de", region: "DE", font: "Libertinus Serif", size: 9.5pt, fill: ink)
  set page(
    paper: "a4",
    margin: (top: 1.6cm, bottom: 2.6cm, left: 2.5cm, right: 2cm),
    footer: context {
      set text(size: 7.5pt, fill: muted)
      line(length: 100%, stroke: 0.5pt + rule)
      grid(
        columns: (1fr, auto),
        [#d.operator.name · #d.operator.address \
          #d.operator.contact.map(c => c.at(0) + " " + c.at(1)).join(" · ") \
          #d.operator.legal.join(" · ")],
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
  let accent = rgb(d.operator.accent)
  grid(
    columns: (1fr, auto),
    [#text(size: 13pt, weight: "bold", fill: accent)[#d.operator.name] \
      #text(size: 8pt, fill: muted)[#d.operator.address]],
    align(right, text(size: 8pt, fill: muted)[
      #for c in d.operator.contact [#c.at(0): #c.at(1) \ ]
    ]),
  )
  line(length: 100%, stroke: 1.5pt + accent)
}

#let recipient(d) = [
  #text(size: 7pt, fill: muted)[#d.operator.name · #d.operator.address] \
  #d.recipient.name \
  #d.recipient.lines.join(linebreak())
]

#let pairs(items) = grid(
  columns: 2,
  column-gutter: 10pt,
  row-gutter: 4pt,
  ..items.map(p => (text(fill: muted, p.at(0)), p.at(1))).flatten(),
)

#let letter(d) = frame(d, {
  let accent = rgb(d.operator.accent)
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
  [#d.closing \ #d.operator.name]
})
