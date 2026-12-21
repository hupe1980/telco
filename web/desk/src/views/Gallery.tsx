import { useState } from "react";
import { ApiError } from "../api/client";
import {
  Badge,
  Button,
  Card,
  Empty,
  Field,
  Loading,
  ModelText,
  Page,
  Problem,
  Sheet,
  Status,
  type Tone,
} from "../ui/bits";

const STATES: [Tone, string, string][] = [
  ["critical", "Fehlgeschlagen", "Die Zustellung an crm ist seit drei Versuchen unterbrochen."],
  ["soon", "Fällig in 2 Tagen", "Der Vertrag verlängert sich ohne Kündigung am 30.11.2026."],
  ["done", "Nachgerechnet", "Die Position stimmt auf den Cent mit der versiegelten Abrechnung überein."],
  ["info", "Wartet auf Bestätigung", "Der Kunde hat die Vertragszusammenfassung noch nicht bestätigt."],
];

const refusal = new ApiError(
  "billd",
  422,
  "bill.unknown-book",
  "Das Preisbuch example-fibre@2027-04 ist nicht geladen.",
  "Preisbuch in TELCO_PRICEBOOKS ablegen und billd neu starten",
  "/book_version",
);

/**
 * Every shared component in every state, on invented data. Review a design change here
 * first, in light, dark and more contrast; the browser check runs axe over all three.
 */
export function Gallery() {
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("Erika Beispiel");
  return (
    <Page
      title="Bausteine"
      lead="Jeder gemeinsame Baustein in jedem Zustand, mit erfundenen Daten."
      actions={<Button onPress={() => setOpen(true)}>Dialog öffnen</Button>}
    >
      <Card title="Zustände">
        <ul className="grid gap-3">
          {STATES.map(([tone, word, sentence]) => (
            <li key={tone} className="grid gap-1.5 sm:grid-cols-[12rem_1fr] sm:items-baseline">
              <span>
                <Badge tone={tone}>{word}</Badge>
              </span>
              <Status tone={tone}>{sentence}</Status>
            </li>
          ))}
          <li>
            <Badge>beendet</Badge>
          </li>
        </ul>
      </Card>
      {STATES.map(([tone, word, sentence]) => (
        <Card key={tone} tone={tone} title={word} aside="Stand 14:02">
          <p>{sentence}</p>
        </Card>
      ))}
      <Card title="Aktionen">
        <div className="flex flex-wrap gap-2">
          <Button variant="primary">Vertrag anlegen</Button>
          <Button>Prüffall laden</Button>
          <Button variant="danger">Kunde löschen</Button>
          <Button variant="primary" isDisabled>
            Freigeben
          </Button>
        </div>
      </Card>
      <Card title="Eingabe">
        <div className="grid max-w-md gap-3">
          <Field label="Name" value={name} onChange={setName} />
          <Field label="Referenz" value="" onChange={() => {}} placeholder="DSGVO-2026-0001" />
        </div>
      </Card>
      <Card title="Text eines Modells">
        <ModelText note="KI-Entwurf, von niemandem geprüft. Jede Zahl steht in der Begründung.">
          Guten Tag, Ihr Tarif begann am 05.11.2026. Deshalb berechnen wir 26 von 30 Tagen.
        </ModelText>
      </Card>
      <Card title="Lädt">
        <Loading what="Das Konto" />
      </Card>
      <Card title="Leer">
        <Empty>Kein Monat wartet.</Empty>
      </Card>
      <Card title="Abgelehnt">
        <Problem error={refusal} />
      </Card>
      <Sheet isOpen={open} onOpenChange={setOpen} title="Rechnungs-E-Mail">
        <Field label="E-Mail" type="email" value="rechnung@stadtwerke.example" onChange={() => {}} />
        <div className="flex justify-end gap-2">
          <Button onPress={() => setOpen(false)}>Abbrechen</Button>
          <Button variant="primary" onPress={() => setOpen(false)}>
            Speichern
          </Button>
        </div>
      </Sheet>
    </Page>
  );
}
