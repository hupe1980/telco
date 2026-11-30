#let d = json("/view.json")
#set document(title: "Einzelverbindungsnachweis · " + d.number, author: "Kundenservice")
#set text(lang: "de", region: "DE", font: "Libertinus Serif", size: 10pt)
#set page(paper: "a4", margin: 1.7cm)
= Einzelverbindungsnachweis
Zur Rechnung #d.number. Die Gesprächsdauer und die berechnete Dauer sind in Sekunden angegeben.
#let price = if d.prices == "net" { "Netto" } else { "Brutto" }
#table(
  columns: (1.3fr, 1.2fr, auto, auto, auto, auto),
  stroke: (bottom: 0.5pt + gray),
  align: (left, left, right, right, right, right),
  table.header([*Beginn*], [*Ziel*], [*Dauer*], [*Berechnet*], [*#price (EUR)*], [*Position*]),
  ..d.calls.map(c => (
    c.answered_at, c.destination, str(c.seconds), str(c.billed_units), c.amount.replace(".", ","),
    if c.lines.len() == 0 { "–" } else { c.lines.map(n => str(n + 1)).join(", ") },
  )).flatten(),
)
