import type { components } from "../../api/contractd.gen";

const channels: Record<string, string> = {
  portal: "Kundenportal",
  phone: "Telefon",
  mail: "Schriftlich",
  desk: "Persönlich",
};
const receiptDate = new Intl.DateTimeFormat("de-DE", {
  timeZone: "Europe/Berlin",
  dateStyle: "medium",
  timeStyle: "long",
});

export function ClaimReceipt({ claim }: { claim: components["schemas"]["OutageClaimReceipt"] }) {
  return (
    <>
      <p className="break-all font-mono text-sm">{claim.id}</p>
      <p>
        {channels[claim.channel] ?? claim.channel} ·{" "}
        <time dateTime={claim.received_at}>{receiptDate.format(new Date(claim.received_at))}</time>
      </p>
    </>
  );
}
