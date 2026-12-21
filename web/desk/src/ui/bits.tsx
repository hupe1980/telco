import type { ReactNode } from "react";
import {
  Button as AriaButton,
  type ButtonProps,
  Dialog,
  Heading,
  Input,
  Label,
  Modal,
  ModalOverlay,
  TextField,
} from "react-aria-components";
import { ApiError } from "../api/client";
import { Icon, STATUS_ICON } from "../design/Icon";

/** The four states: refused or failed, a deadline is near, settled, waiting on someone. */
export type Tone = keyof typeof STATUS_ICON;

const INK = { critical: "text-critical", soon: "text-soon", done: "text-done", info: "text-info" };
const TINT = {
  critical: "bg-critical-fill text-critical",
  soon: "bg-soon-fill text-soon",
  done: "bg-done-fill text-done",
  info: "bg-info-fill text-info",
};

/** The look of a button, for a link that acts like one. */
export const action = {
  primary:
    "inline-flex items-center gap-2 rounded-control bg-accent px-3.5 py-1.5 text-headline text-text-on-accent transition-opacity hover:opacity-90",
  quiet:
    "inline-flex items-center gap-2 rounded-control border border-control-edge bg-surface-raised px-3.5 py-1.5 text-headline transition-colors hover:bg-fill",
};

export function Page({
  title,
  lead,
  actions,
  children,
}: {
  title: string;
  lead?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <main
      id="desk-content"
      tabIndex={-1}
      className="mx-auto w-full max-w-6xl px-4 py-6 outline-none [overflow-wrap:anywhere] sm:px-(--page-gutter) lg:px-(--page-gutter-wide)"
    >
      <div className="mb-5 flex flex-wrap items-end justify-between gap-3">
        <div className="min-w-0">
          <h1 className="text-large-title font-semibold">{title}</h1>
          {lead && <p className="measure mt-1 text-text-2">{lead}</p>}
        </div>
        {actions}
      </div>
      <div className="grid min-w-0 gap-4">{children}</div>
    </main>
  );
}

/** A panel. A tone adds the state's icon to its title; the surface stays quiet. */
export function Card({
  title,
  aside,
  children,
  tone,
}: {
  title?: ReactNode;
  aside?: ReactNode;
  children: ReactNode;
  tone?: Tone | undefined;
}) {
  return (
    <section className="min-w-0 rounded-panel border border-separator bg-surface p-4 sm:p-5">
      {(title || aside) && (
        <div className="mb-3 flex flex-wrap items-baseline justify-between gap-2">
          {title && (
            <h2 className="flex items-center gap-2 text-title3 font-semibold">
              {tone && <Icon name={STATUS_ICON[tone]} className={INK[tone]} />}
              {title}
            </h2>
          )}
          {aside && <div className="text-text-2">{aside}</div>}
        </div>
      )}
      {children}
    </section>
  );
}

/** A service's refusal, verbatim: what it said, its code, and the fix when it named one. */
export function Problem({ error }: { error: unknown }) {
  const e = error instanceof ApiError ? error : null;
  return (
    <div role="alert" className="flex gap-2 rounded-control bg-critical-fill p-3">
      <Icon name={STATUS_ICON.critical} className="mt-px shrink-0 text-critical" />
      <div className="min-w-0">
        <p className="font-semibold text-critical">{e ? e.detail : String(error)}</p>
        {e && (
          <p className="mt-1">
            <code>{e.code}</code> · {e.service}
            {e.pointer && (
              <>
                {" "}
                · <code>{e.pointer}</code>
              </>
            )}
            {e.fix ? ` · ${e.fix}` : ""}
          </p>
        )}
      </div>
    </div>
  );
}

export function Loading({ what }: { what: string }) {
  return (
    <div className="loading-late grid gap-2" aria-live="polite">
      <p className="text-text-2">{what} wird geladen …</p>
      <span aria-hidden="true" className="h-3 w-3/4 rounded-control bg-fill" />
      <span aria-hidden="true" className="h-3 w-1/2 rounded-control bg-fill" />
    </div>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return <p className="py-6 text-center text-text-2">{children}</p>;
}

/** A state as word, icon and tint together. Without a tone it is a plain grey label. */
export function Badge({ children, tone }: { children: ReactNode; tone?: Tone | undefined }) {
  return (
    <span
      className={`inline-flex items-baseline gap-1 rounded-control px-2 py-0.5 text-callout font-semibold ${tone ? TINT[tone] : "bg-fill text-text-2"}`}
    >
      {tone && <Icon name={STATUS_ICON[tone]} size={14} className="shrink-0 self-center" />}
      <span className="min-w-0">{children}</span>
    </span>
  );
}

/** One sentence that states a condition: the state's icon and ink, no tint. */
export function Status({
  tone,
  role,
  children,
}: {
  tone: Tone;
  role?: "alert" | "status";
  children: ReactNode;
}) {
  return (
    <p role={role} className={`flex gap-1.5 ${INK[tone]}`}>
      <Icon name={STATUS_ICON[tone]} className="mt-px shrink-0" />
      <span className="min-w-0">{children}</span>
    </p>
  );
}

/** Text a model wrote: its own rule and icon, and the words that nobody has checked it. */
export function ModelText({ note, children }: { note: string; children: ReactNode }) {
  return (
    <figure className="grid gap-1.5 border-l-2 border-ai pl-3">
      <figcaption className="flex items-center gap-1.5 text-callout font-semibold text-ai">
        <Icon name="sparkle" size={14} className="shrink-0" />
        {note}
      </figcaption>
      <blockquote className="measure whitespace-pre-line">{children}</blockquote>
    </figure>
  );
}

export function Button({
  variant,
  className,
  ...props
}: ButtonProps & { variant?: "primary" | "quiet" | "danger" | undefined }) {
  const look =
    variant === "primary"
      ? action.primary
      : variant === "danger"
        ? `${action.quiet} text-critical`
        : action.quiet;
  return (
    <AriaButton
      {...props}
      className={`${look} disabled:cursor-not-allowed disabled:opacity-40 ${typeof className === "string" ? className : ""}`}
    />
  );
}

export function Field({
  label,
  value,
  onChange,
  type,
  placeholder,
  autoFocus,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  type?: string;
  placeholder?: string;
  autoFocus?: boolean;
}) {
  return (
    <TextField
      value={value}
      onChange={onChange}
      className="grid min-w-0 gap-1"
      autoFocus={autoFocus ?? false}
    >
      <Label className="text-text-2">{label}</Label>
      <Input
        type={type ?? "text"}
        placeholder={placeholder ?? ""}
        className="w-full min-w-0 rounded-control border border-control-edge bg-surface-raised px-3 py-2"
      />
    </TextField>
  );
}

/** A modal dialog: a heading, its fields, and one primary action. */
export function Sheet({
  isOpen,
  onOpenChange,
  title,
  children,
}: {
  isOpen: boolean;
  onOpenChange: (o: boolean) => void;
  title: string;
  children: ReactNode;
}) {
  return (
    <ModalOverlay
      isOpen={isOpen}
      onOpenChange={onOpenChange}
      isDismissable
      className="fixed inset-0 z-50 grid place-items-center bg-scrim p-4"
    >
      <Modal className="max-h-[calc(100dvh-2rem)] w-full max-w-md overflow-y-auto rounded-panel border border-separator bg-surface-raised p-5">
        <Dialog className="grid gap-4 outline-none">
          <Heading slot="title" className="text-title2 font-semibold">
            {title}
          </Heading>
          {children}
        </Dialog>
      </Modal>
    </ModalOverlay>
  );
}
