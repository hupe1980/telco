import { parseDateTime, toCalendarDateTime, toZoned } from "@internationalized/date";

const zone = "Europe/Berlin";
const offsetFormat = new Intl.DateTimeFormat("de-DE", { timeZone: zone, timeZoneName: "longOffset" });
const localDateTime = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(?::\d{2}(?:\.\d{1,3})?)?$/;

/** All instants matching an HTML local date and time in Berlin, earliest first. */
export function berlinInstants(value: string): { instant: string; offset: string }[] {
  if (!localDateTime.test(value) || value.startsWith("0000-")) return [];
  let local: ReturnType<typeof parseDateTime>;
  try {
    local = parseDateTime(value);
  } catch {
    return [];
  }

  const earlier = toZoned(local, zone, "earlier");
  // A skipped wall time is shifted to another hour by both disambiguations.
  if (toCalendarDateTime(earlier).toString() !== local.toString()) return [];
  const later = toZoned(local, zone, "later");
  const matches = earlier.offset === later.offset ? [earlier] : [earlier, later];
  return matches.map((match) => {
    const offset = offsetFormat.formatToParts(match.toDate()).find((part) => part.type === "timeZoneName");
    return { instant: match.toAbsoluteString(), offset: offset?.value.replace("GMT", "UTC") ?? "" };
  });
}
