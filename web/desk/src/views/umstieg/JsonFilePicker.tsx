import type { RefObject } from "react";

/** Preserve native file selection and keyboard operation while allowing the same file to be reopened. */
export function JsonFilePicker({
  picker,
  label,
  onFile,
}: {
  picker: RefObject<HTMLInputElement | null>;
  label: string;
  onFile: (file: File) => void;
}) {
  return (
    <label className="inline-flex max-w-full cursor-pointer">
      <input
        ref={picker}
        className="peer sr-only"
        type="file"
        accept="application/json,.json"
        onChange={(e) => {
          const file = e.currentTarget.files?.[0];
          e.currentTarget.value = "";
          if (file) onFile(file);
        }}
      />
      <span className="rounded-control border border-control-edge bg-surface px-3 py-2 text-body font-semibold text-accent hover:bg-fill peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-accent">
        {label}
      </span>
    </label>
  );
}
