import { describe, expect, it } from "vitest";
import { berlinInstants } from "../lib/berlin-time";

describe("Berlin receipt time", () => {
  it("resolves winter and summer midnights to the previous UTC date", () => {
    expect(berlinInstants("2026-01-15T00:15")).toEqual([
      { instant: "2026-01-14T23:15:00.000Z", offset: "UTC+01:00" },
    ]);
    expect(berlinInstants("2026-07-15T00:15:01.123")).toEqual([
      { instant: "2026-07-14T22:15:01.123Z", offset: "UTC+02:00" },
    ]);
  });

  it("rejects the skipped hour and keeps the adjacent real minutes", () => {
    expect(berlinInstants("2026-03-29T01:59")[0]?.instant).toBe("2026-03-29T00:59:00.000Z");
    expect(berlinInstants("2026-03-29T02:30")).toEqual([]);
    expect(berlinInstants("2026-03-29T03:00")[0]?.instant).toBe("2026-03-29T01:00:00.000Z");
  });

  it("returns both occurrences of 02:30 in chronological order with their offsets", () => {
    expect(berlinInstants("2026-10-25T02:30")).toEqual([
      { instant: "2026-10-25T00:30:00.000Z", offset: "UTC+02:00" },
      { instant: "2026-10-25T01:30:00.000Z", offset: "UTC+01:00" },
    ]);
  });

  it.each(["", "2026-03-00T09:00", "2026-02-30T09:00", "2026-05-01", "2026-10-25T02:30Z"])(
    "rejects incomplete or invalid local time %j",
    (value) => expect(berlinInstants(value)).toEqual([]),
  );
});
