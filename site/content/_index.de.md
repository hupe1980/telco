+++
title = "telco"
template = "index.html"

[extra]
is_home = true
kicker = "Telekommunikations-Abrechnung für Deutschland"
status = "<strong>Vor 1.0</strong> · experimentell · Schnittstellen können sich zwischen Minor-Versionen ändern"
headline = "Vom ersten Anruf bis zur Rechnung."
intro = "Verträge führen, Nutzung tarifieren und Rechnungen stellen mit telco. Jede Position trägt Tarif, Einheiten und Rundung hinter dem Betrag, den die Kundin oder der Kunde sieht."
cta_primary = "Demo starten"
cta_secondary = "Dokumentation lesen (Englisch)"
slip_caption = "Beispielposition"
slip_what = "Anruf in ein Mobilfunknetz"
slip_amount = "0,38 €"
slip_rows = [["Verbindungsdauer", "61 Sekunden"], ["Taktung", "60 Sekunden"], ["Berechnet", "2 × 0,19 €"]]
slip_link = "Den Anruf durch die Abrechnung verfolgen"
why_title = "Warum kostet diese Zeile 43,54 €?"
why_text = "telco rechnet jede Zeile einer versiegelten Rechnung aus den aufbewahrten Daten und dem festgeschriebenen Tarif nach und sagt dann, woraus sie besteht. Jede Aussage nennt ihren Beleg: die Tarifregel, das Vertragsdatum, die Nutzungsdatensätze. Was sich nicht belegen lässt, wird als offen gezeigt, statt geraten."
why_link = "Wie Positionen erklärt werden"
why_claims = [["„Glasfaser 1000“ kostet 43,54 € laut Preisbuch 2026-11.", "Tarif example-fibre@2026-11 · plan.glasfaser-1000.recurring.base"], ["Anteilig für 27 von 31 Tagen, weil der Vertrag am 05.10.2026 beginnt.", "Vertragsbeginn 05.10.2026"]]
why_verdict = "nachgerechnet"
desk_title = "Am Betreiber-Desk"
desk_text = "Angebote vor dem Vertragsschluss prüfen, angehaltene Rechnungen klären oder eine versiegelte Rechnung neben den Fakten öffnen, aus denen sie entstand. Jede Rechnungszeile beantwortet „Warum?“. Der Desk nutzt dieselben Schnittstellen wie Ihre Integrationen."
desk_link = "Den Desk ansehen"
portal_title = "Im Kundenportal"
portal_text = "Kundinnen und Kunden prüfen eine Glasfaser-Rechnung Zeile für Zeile, speichern das Original-PDF und verfolgen einen Einwand bis zur Antwort."
portal_links = [["Kundenportal betreiben", "@/docs/selfcare.md"], ["Kunden-API anbinden", "@/docs/portal-api.md"]]
shot_alt = "Deutsche Rechnung mit Zahlungsangaben und erklärten Positionen im Desk"
paths_title = "Auf telco aufbauen"
paths = [
  ["Einen Tarif schreiben", "Preise, Inklusivvolumen und Rabatte in TOML beschreiben und die erwarteten Rechnungszeilen testen, bevor ein Preisbuch gilt.", "Tarif-Playground öffnen", "@/playground.md"],
  ["Partner anbinden", "Vorleistungsabrechnung bei Fertigmeldung des Carriers starten oder Partnern ihre Rechnungen über TMF678 bereitstellen.", "Carrier anbinden", "@/docs/open-access.md"],
  ["Die Engine einbetten", "Preisbuch und Nutzungsdatensätze an die Rust-Bibliothek übergeben und einen Monat in der eigenen Anwendung berechnen.", "Einen Monat in Rust tarifieren", "@/docs/getting-started.md"],
  ["Einen Dienst ersetzen", "Einen eigenen Dienst mit demselben Feed, signierten Webhooks, Schlüsseln und Fehlermeldungen wie telco schreiben, ohne dass Abonnenten einen Unterschied merken.", "Einen Dienst bauen", "@/docs/build-a-service.md"],
]
faq_title = "Häufige Fragen"
faq = [
  ["Was ist telco?", "Open-Source-Abrechnung für Telekommunikationsanbieter in Deutschland. telco macht aus Vertrag, Tarif und gemessener Nutzung eine versiegelte Rechnung: als Rust-Dienste mit Betreiber-Desk, Bausteinen für ein Kundenportal und einer einbettbaren Tarifierungsbibliothek."],
  ["Welche Rechnungsformate erzeugt telco?", "Ein PDF für die Kundschaft sowie E-Rechnungen als XRechnung und ZUGFeRD nach EN 16931, alle aus demselben versiegelten Inhalt."],
  ["Lässt sich nachvollziehen, warum etwas berechnet wurde?", "Ja. Jede Position speichert Tarifversion, gemessene Einheiten, Rundung und Nutzungsdatensätze. Jede Zeile einer versiegelten Rechnung lässt sich nachrechnen und mit Belegen erklären, im Desk oder mit telco why."],
  ["Entscheidet ein KI-Modell etwas?", "Nein. Regeln entscheiden, was eine Zeile bedeutet und warum sich eine Rechnung geändert hat. Ein optionales Modell darf eine bestätigte Erklärung nur als Antwortentwurf umformulieren; ein Entwurf mit einer Zahl, die nicht in der Erklärung steht, wird zurückgehalten."],
  ["Ist telco produktionsreif?", "Noch nicht. telco ist vor Version 1.0 und experimentell; Schnittstellen können sich zwischen Minor-Versionen ändern. Testen Sie mit Ihren Partnern vor dem produktiven Einsatz."],
  ["Unter welcher Lizenz steht telco?", "MIT oder Apache-2.0, nach Wahl."],
]
+++
