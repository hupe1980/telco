import { useNavigate } from "@tanstack/react-router";
import { useEffect, useRef, useState } from "react";
import {
  Autocomplete,
  Dialog,
  Input,
  Menu,
  MenuItem,
  Modal,
  ModalOverlay,
  SearchField,
} from "react-aria-components";
import { Icon, type IconName } from "../design/Icon";
import { areas } from "./areas";
import { Button, Sheet } from "./bits";
import { names } from "./names";

const OFF = "telco.desk.keys-off";
/** How long `g` waits for its letter. */
const CHORD = 1500;
const SEARCH = "kunden-suchen";

const typing = (target: EventTarget | null) =>
  target instanceof HTMLElement &&
  (target.isContentEditable || target.matches("input, textarea, select, [role=combobox]"));

export const commandKey = () => (navigator.platform.includes("Mac") ? "⌘ K" : "Strg K");

function Key({ children }: { children: string }) {
  return (
    <kbd className="rounded-[4px] border border-separator bg-fill px-1.5 text-caption text-text-2">
      {children}
    </kbd>
  );
}

const items: { id: string; label: string; icon: IconName; key?: string }[] = [
  ...areas.map((a) => ({ id: a.to, label: a.label, icon: a.icon, key: a.key })),
  { id: "/neukunde", label: "Neukunde anlegen", icon: "person" },
];

/**
 * The keyboard's way through the Desk: ⌘K or Ctrl K opens every area by name, `g` and a
 * letter goes to one, `/` searches, `?` lists the keys. Single keys do nothing while a
 * person types or a dialog is open, and the key list switches them off (WCAG 2.1.4).
 */
export function Palette({
  isOpen,
  onOpenChange,
  onSearch,
}: {
  isOpen: boolean;
  onOpenChange: (open: boolean) => void;
  onSearch: () => void;
}) {
  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const [help, setHelp] = useState(false);
  const [off, setOff] = useState(() => localStorage.getItem(OFF) === "1");
  const chord = useRef(0);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        onOpenChange(true);
        return;
      }
      if (off || e.metaKey || e.ctrlKey || e.altKey || typing(e.target)) return;
      const waiting = Date.now() - chord.current < CHORD;
      chord.current = 0;
      const area = waiting ? areas.find((a) => a.key === e.key) : undefined;
      if (area) void navigate({ to: area.to });
      else if (e.key === "g") chord.current = Date.now();
      else if (e.key === "/") onSearch();
      else if (e.key === "?") setHelp(true);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [navigate, off, onOpenChange, onSearch]);

  const close = (open: boolean) => {
    onOpenChange(open);
    if (!open) setQuery("");
  };
  const choose = (id: string) => {
    const q = query.trim();
    close(false);
    if (id === SEARCH) void navigate({ to: "/konten", search: { q } });
    else void navigate({ to: id });
  };

  return (
    <>
      <ModalOverlay
        isOpen={isOpen}
        onOpenChange={close}
        isDismissable
        className="fixed inset-0 z-50 flex items-start justify-center bg-scrim p-4 pt-[12dvh]"
      >
        <Modal className="w-full max-w-lg overflow-hidden rounded-panel border border-separator bg-surface-raised">
          <Dialog aria-label={names.palette} className="outline-none">
            <Autocomplete
              inputValue={query}
              onInputChange={setQuery}
              filter={(text, input) =>
                text === SEARCH || text.toLocaleLowerCase("de").includes(input.trim().toLocaleLowerCase("de"))
              }
            >
              <SearchField
                aria-label={names.commands}
                autoFocus
                className="flex items-center gap-2 border-b border-separator px-4"
              >
                <Icon name="search" className="text-text-2" />
                <Input
                  placeholder="Bereich oder Kunde"
                  className="w-full min-w-0 bg-transparent py-3 text-title3 outline-none"
                />
              </SearchField>
              <Menu
                aria-label={names.commands}
                onAction={(id) => choose(String(id))}
                className="max-h-[50dvh] overflow-y-auto p-2 outline-none"
              >
                {items.map((item) => (
                  <MenuItem key={item.id} id={item.id} textValue={item.label} className={option}>
                    <Icon name={item.icon} className="text-text-2" />
                    <span className="grow">{item.label}</span>
                    {item.key && !off && (
                      <span aria-hidden="true" className="flex gap-1">
                        <Key>g</Key>
                        <Key>{item.key}</Key>
                      </span>
                    )}
                  </MenuItem>
                ))}
                <MenuItem id={SEARCH} textValue={SEARCH} className={option}>
                  <Icon name="search" className="text-text-2" />
                  {query.trim() ? `Kunden suchen: „${query.trim()}“` : "Kunden suchen"}
                </MenuItem>
              </Menu>
            </Autocomplete>
          </Dialog>
        </Modal>
      </ModalOverlay>
      <Sheet isOpen={help} onOpenChange={setHelp} title="Tasten">
        <dl className="grid grid-cols-[auto_1fr] items-baseline gap-x-4 gap-y-1.5">
          <dt>
            <Key>{commandKey()}</Key>
          </dt>
          <dd>Bereich oder Kunde öffnen</dd>
          <dt>
            <Key>/</Key>
          </dt>
          <dd>Kunden suchen</dd>
          <dt>
            <Key>?</Key>
          </dt>
          <dd>Diese Liste</dd>
          {areas.map((a) => (
            <div key={a.to} className="contents">
              <dt className="flex gap-1">
                <Key>g</Key>
                <Key>{a.key}</Key>
              </dt>
              <dd>{a.label}</dd>
            </div>
          ))}
        </dl>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            className="size-4"
            checked={!off}
            onChange={(e) => {
              const next = !e.target.checked;
              setOff(next);
              if (next) localStorage.setItem(OFF, "1");
              else localStorage.removeItem(OFF);
            }}
          />
          Einzelne Tasten verwenden
        </label>
        <div className="flex justify-end">
          <Button variant="primary" onPress={() => setHelp(false)}>
            Liste schließen
          </Button>
        </div>
      </Sheet>
      <button
        type="button"
        onClick={() => setHelp(true)}
        className="mt-auto flex min-h-8 items-center gap-2.5 rounded-control px-2.5 text-text-2 hover:bg-fill max-md:hidden"
      >
        <Icon name="info" />
        Tasten
      </button>
    </>
  );
}

const option =
  "flex min-h-8 cursor-pointer items-center gap-2.5 rounded-control px-2.5 outline-none data-focused:bg-fill-strong";
