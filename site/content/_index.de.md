+++
title = "telco"
template = "index.html"

[extra]
is_home = true
kicker = "Telekommunikations-Abrechnung für Deutschland"
status = "<strong>Vor 1.0</strong> · experimentell · Schnittstellen können sich zwischen Minor-Versionen ändern"
headline = "Jede Zeile der Rechnung, erklärt."
intro = "telco ist Open-Source-Abrechnung für Telekommunikationsanbieter in Deutschland. Es führt Verträge, tarifiert Nutzung, erklärt jede Position mit Tarif, Einheiten und Rundung und übergibt jeden abgeschlossenen Monat an das Kontosystem, das Ihre Rechnungen stellt."
cta_primary = "Demo starten"
cta_secondary = "Dokumentation lesen (Englisch)"
slip_caption = "Beispielposition"
slip_what = "Anruf in ein Mobilfunknetz"
slip_amount = "0,38 €"
slip_rows = [["Verbindungsdauer", "61 Sekunden"], ["Taktung", "60 Sekunden"], ["Berechnet", "2 × 0,19 €"]]
slip_link = "Den Anruf durch die Abrechnung verfolgen"
why_title = "Warum kostet diese Zeile 43,54 €?"
why_text = "telco rechnet jede Zeile eines abgeschlossenen Monats aus den aufbewahrten Daten und dem festgeschriebenen Tarif nach und sagt dann, woraus sie besteht. Jede Aussage nennt ihren Beleg: die Tarifregel, das Vertragsdatum, die Nutzungsdatensätze. Was sich nicht belegen lässt, wird als offen gezeigt, statt geraten."
why_link = "Wie Positionen erklärt werden"
why_claims = [["„Glasfaser 1000“ kostet 43,54 € laut Preisbuch 2026-11.", "Tarif example-fibre@2026-11 · plan.glasfaser-1000.recurring.base"], ["Anteilig für 27 von 31 Tagen, weil der Vertrag am 05.10.2026 beginnt.", "Vertragsbeginn 05.10.2026"]]
why_verdict = "nachgerechnet"
desk_title = "Am Betreiber-Desk"
desk_text = "Angebote vor dem Vertragsschluss prüfen, angehaltene Monate klären oder einen abgeschlossenen Monat neben den Fakten öffnen, aus denen er entstand. Jede Zeile beantwortet „Warum?“. Der Desk nutzt dieselben Schnittstellen wie Ihre Integrationen."
desk_link = "Den Desk ansehen"
portal_title = "Im Kundenportal"
portal_text = "Kundinnen und Kunden prüfen eine Glasfaser-Rechnung Zeile für Zeile, sehen ihre Einzelverbindungen und verfolgen einen Einwand bis zur Antwort."
portal_links = [["Kundenportal betreiben", "@/docs/selfcare.md"], ["Kunden-API anbinden", "@/docs/portal-api.md"]]
shot_alt = "Ein abgeschlossener Monat im Desk, eine Zeile bis zum Beleg geöffnet"
paths_title = "Auf telco aufbauen"
paths = [
  ["Einen Tarif schreiben", "Preise, Inklusivvolumen und Rabatte in TOML beschreiben und die erwarteten Rechnungszeilen testen, bevor ein Preisbuch gilt.", "Tarif-Playground öffnen", "@/playground.md"],
  ["Partner anbinden", "Vorleistungsabrechnung bei Fertigmeldung des Carriers starten.", "Carrier anbinden", "@/docs/open-access.md"],
  ["Die Engine einbetten", "Preisbuch und Nutzungsdatensätze an die Rust-Bibliothek übergeben und einen Monat in der eigenen Anwendung berechnen.", "Einen Monat in Rust tarifieren", "@/docs/getting-started.md"],
  ["Einen Dienst ersetzen", "Einen eigenen Dienst mit demselben Feed, signierten Webhooks, Schlüsseln und Fehlermeldungen wie telco schreiben, ohne dass Abonnenten einen Unterschied merken.", "Einen Dienst bauen", "@/docs/build-a-service.md"],
]
faq_title = "Häufige Fragen"
faq = [
  ["Was ist telco?", "Open-Source-Abrechnung für Telekommunikationsanbieter in Deutschland. telco macht aus Vertrag, Tarif und gemessener Nutzung fertige, erklärte Positionen und führt Prepaid-Guthaben: als Rust-Dienste mit Betreiber-Desk, Bausteinen für ein Kundenportal und einer einbettbaren Tarifierungsbibliothek."],
  ["Stellt telco die Rechnung?", "Nein. telco übergibt jeden abgeschlossenen Monat an das Kontosystem: konto oder ein anderes System, das dieselbe signierte Übergabe annimmt. Es stellt die Rechnung, führt das Kundenkonto und verbucht Zahlungen. So passen Telekommunikation, Strom und Wasser auf eine Rechnung. Die Demo startet beides."],
  ["Bekommen Geschäftskunden eine E-Rechnung?", "Ja. Ein Unternehmen in Deutschland erhält seine Rechnung elektronisch, wie es die E-Rechnungspflicht verlangt: per PEPPOL, wenn das Konto eine PEPPOL-ID oder die Leitweg-ID einer Behörde hat, sonst per E-Mail. telco lehnt ein Geschäftskonto ohne einen dieser Wege ab; die XRechnung stellt das Kontosystem aus."],
  ["Wie kommt eine Aufladung aufs Prepaid-Guthaben?", "Der Kunde überweist mit der RF-Referenz des Guthabens. Das Kontosystem bucht die Zahlung und meldet sie als payment-outcome@1, das Guthaben steigt von selbst. Bucht die Bank die Überweisung zurück, sinkt es um denselben Betrag, und der Verlauf nennt den Grund in klarem Deutsch."],
  ["Lässt sich nachvollziehen, warum etwas berechnet wurde?", "Ja. Jede Position speichert Tarifversion, gemessene Einheiten, Rundung und Nutzungsdatensätze. Jede Zeile eines abgeschlossenen Monats lässt sich nachrechnen und mit Belegen erklären, im Desk oder mit telco why."],
  ["Entscheidet ein KI-Modell etwas?", "Nein. Regeln entscheiden, was eine Zeile bedeutet und warum sich eine Rechnung geändert hat. Ein optionales Modell darf eine bestätigte Erklärung nur als Antwortentwurf umformulieren; ein Entwurf mit einer Zahl, die nicht in der Erklärung steht, wird zurückgehalten."],
  ["Ist telco produktionsreif?", "telco ist vor Version 1.0 und experimentell: Schnittstellen können sich zwischen Minor-Versionen ändern. Testen Sie mit Ihren Partnern vor dem produktiven Einsatz."],
  ["Unter welcher Lizenz steht telco?", "MIT oder Apache-2.0, nach Wahl."],
]
+++
