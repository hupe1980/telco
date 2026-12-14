+++
title = "telco"
template = "index.html"

[extra]
is_home = true
kicker = "Telecom billing for Germany"
status = "<strong>Pre-1.0</strong> · experimental · APIs can change between minor versions"
headline = "From the first call to the final bill."
intro = "Run contracts, rate usage and issue invoices with telco. Every charge carries the tariff, units and rounding behind the amount a customer sees."
cta_primary = "Run the demo"
cta_secondary = "Explore the documentation"
slip_caption = "Example charge"
slip_what = "Call to a mobile number"
slip_amount = "€0.38"
slip_rows = [["Connected time", "61 seconds"], ["Billing increment", "60 seconds"], ["Rated usage", "2 × €0.19"]]
slip_link = "Follow the call through billing"
why_title = "Why does this line cost 43,54 €?"
why_text = "telco recomputes every line of a sealed bill from its retained facts and the pinned tariff, then states what it consists of. Each claim cites its evidence: the tariff rule, the contract date, the usage records. A line it cannot prove says what is missing instead of guessing."
why_link = "How charges are explained"
why_claims = [["„Glasfaser 1000“ kostet 43,54 € laut Preisbuch 2026-11.", "Tarif example-fibre@2026-11 · plan.glasfaser-1000.recurring.base"], ["Anteilig für 27 von 31 Tagen, weil der Vertrag am 05.10.2026 beginnt.", "Vertragsbeginn 05.10.2026"]]
why_verdict = "nachgerechnet"
desk_title = "At the operator’s desk"
desk_text = "Review a quote before signup, resolve a held invoice or open a sealed bill beside the facts that produced it. Every invoice line answers „Warum?“. The Desk uses the same APIs as your integrations."
desk_link = "Tour the Desk"
portal_title = "In the customer portal"
portal_text = "Customers can check a fibre bill line by line, save the original PDF and follow an objection through to its answer."
portal_links = [["Host the customer portal", "@/docs/selfcare.md"], ["Integrate the customer API", "@/docs/portal-api.md"]]
shot_alt = "German invoice with payment details and an itemised explanation in the Desk"
paths_title = "Build on telco"
paths = [
  ["Write a tariff", "Describe prices, allowances and discounts in TOML. Test the expected invoice lines before using a book.", "Try the tariff playground", "@/playground.md"],
  ["Connect a partner", "Start wholesale billing on carrier completion, or let a partner retrieve its sealed invoices through TMF678.", "Connect a carrier", "@/docs/open-access.md"],
  ["Embed the engine", "Pass a price book and usage records to the Rust library to calculate a month of charges in your own application.", "Rate a month in Rust", "@/docs/getting-started.md"],
  ["Replace a service", "Write your own service with the same feed, signed webhooks, keys and problems as telco’s, so subscribers cannot tell the difference.", "Build a service", "@/docs/build-a-service.md"],
]
faq_title = "Questions"
faq = [
  ["What is telco?", "Open-source billing for telecom operators in Germany. It turns a contract, its tariff and measured usage into a sealed invoice, as Rust services with an operator Desk, a customer portal kit and an embeddable rating library."],
  ["Which invoice formats does telco produce?", "A PDF for the customer, and XRechnung and ZUGFeRD e-invoices following EN 16931, all rendered from the same sealed content."],
  ["Can I see why a charge was billed?", "Yes. Every charge records its tariff version, measured units, rounding and usage records, and every line of a sealed bill can be recomputed and explained with cited evidence, in the Desk or with telco why."],
  ["Does an AI model decide anything?", "No. Rules decide what a line means and why a bill changed. An optional model may only reword a confirmed explanation as a reply draft, and a draft with any number the explanation does not hold is withheld."],
  ["Is telco ready for production?", "Not yet. telco is pre-1.0 and experimental; APIs can change between minor versions. Test with your counterparties before production use."],
  ["What licence does telco use?", "MIT or Apache-2.0, at your option."],
]
+++
