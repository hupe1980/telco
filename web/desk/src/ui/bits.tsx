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
      className="desk-page mx-auto w-full max-w-6xl px-4 py-6 sm:px-7 lg:px-9 lg:py-8"
    >
      <div className="mb-5 flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{title}</h1>
          {lead && <p className="mt-1 text-muted">{lead}</p>}
        </div>
        {actions}
      </div>
      <div className="grid min-w-0 gap-4">{children}</div>
    </main>
  );
}

export function Card({
  title,
  aside,
  children,
  tone,
}: {
  title?: ReactNode;
  aside?: ReactNode;
  children: ReactNode;
  tone?: "warn" | "accent";
}) {
  const toneClass =
    tone === "warn"
      ? "border-warn/40 bg-warn-soft"
      : tone === "accent"
        ? "border-accent/30 bg-accent-soft"
        : "border-line bg-paper";
  return (
    <section className={`min-w-0 rounded-2xl border ${toneClass} p-4 sm:p-5`}>
      {(title || aside) && (
        <div className="mb-3 flex flex-wrap items-baseline justify-between gap-2">
          {title && <h2 className="text-base font-semibold">{title}</h2>}
          {aside && <div className="text-sm text-muted">{aside}</div>}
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
    <div role="alert" className="rounded-xl border border-warn/40 bg-warn-soft p-3 text-sm">
      <p className="font-medium">{e ? e.detail : String(error)}</p>
      {e && (
        <p className="mt-1 text-muted">
          <code className="font-mono">{e.code}</code> · {e.service}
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
  );
}

export function Loading({ what }: { what: string }) {
  return (
    <p className="animate-pulse text-sm text-muted" aria-live="polite">
      {what} wird geladen …
    </p>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return <p className="py-6 text-center text-muted">{children}</p>;
}

export function Badge({
  children,
  tone,
}: {
  children: ReactNode;
  tone?: "ok" | "warn" | "muted" | "accent";
}) {
  const t = {
    ok: "bg-accent-soft text-ok",
    warn: "bg-warn-soft text-warn",
    accent: "bg-accent-soft text-accent",
    muted: "bg-soft text-muted",
  }[tone ?? "muted"];
  return (
    <span className={`inline-flex items-center rounded-full px-2 py-0.5 text-xs font-medium ${t}`}>
      {children}
    </span>
  );
}

export function Button({
  variant,
  className,
  ...props
}: ButtonProps & { variant?: "primary" | "quiet" | "danger" }) {
  const v =
    variant === "primary"
      ? "bg-accent text-paper hover:opacity-90"
      : variant === "danger"
        ? "bg-warn text-paper hover:opacity-90"
        : "border border-line bg-raise hover:bg-soft";
  return (
    <AriaButton
      {...props}
      className={`inline-flex items-center gap-2 rounded-full px-4 py-1.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-40 ${v} ${typeof className === "string" ? className : ""}`}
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
      <Label className="text-sm text-muted">{label}</Label>
      <Input
        type={type ?? "text"}
        placeholder={placeholder ?? ""}
        className="w-full min-w-0 rounded-lg border border-line bg-raise px-3 py-2 outline-none focus:border-accent"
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
      className="fixed inset-0 z-50 grid place-items-center bg-black/40 p-4"
    >
      <Modal className="max-h-[calc(100dvh-2rem)] w-full max-w-md overflow-y-auto rounded-2xl border border-line bg-paper p-5 shadow-xl">
        <Dialog className="grid gap-4 outline-none">
          <Heading slot="title" className="text-lg font-semibold">
            {title}
          </Heading>
          {children}
        </Dialog>
      </Modal>
    </ModalOverlay>
  );
}
