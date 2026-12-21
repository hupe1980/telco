/** The keyboard's way through the Desk: palette, area keys, search, key list, off switch. */
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { areas } from "../ui/areas";
import { open, serve } from "./edge";

const home = async () => {
  serve({
    "/api/billd/holds": { items: [], next: null },
    "/api/billd/handoffs": { connected: true, items: [], next: null },
    "/api/contractd/status": { status: "ok", subscribers: [] },
    "/api/contractd/customers": { items: [], next: null },
    "/api/contractd/carrier-orders": [],
  });
  open("/");
  await screen.findByRole("heading", { level: 1, name: "Eingang" });
};
const title = (name: string) => screen.findByRole("heading", { level: 1, name });

beforeEach(() => localStorage.clear());
afterEach(() => vi.unstubAllGlobals());

describe("the Desk's keys", () => {
  it("gives every area its own letter", () => {
    expect(new Set(areas.map((a) => a.key)).size).toBe(areas.length);
  });

  it("goes to an area with g and its letter", async () => {
    await home();
    await userEvent.keyboard("gn");
    expect(await title("Netzaufträge")).toBeVisible();
  });

  it("opens an area from the palette and searches a customer by name", async () => {
    await home();
    await userEvent.keyboard("{Control>}k{/Control}");
    await userEvent.keyboard("netz{Enter}");
    expect(await title("Netzaufträge")).toBeVisible();
    await userEvent.keyboard("{Control>}k{/Control}");
    await userEvent.keyboard("Anna{Enter}");
    expect(await screen.findByText("Niemand passt zu „Anna“.")).toBeVisible();
  });

  it("does nothing while a person types or a dialog is open", async () => {
    await home();
    const search = screen.getByRole("textbox", { name: "Kunden suchen" });
    await userEvent.type(search, "gn?/");
    expect(search).toHaveValue("gn?/");
    expect(screen.queryByRole("dialog")).toBeNull();
    (document.activeElement as HTMLElement).blur();
    await userEvent.keyboard("?");
    const list = await screen.findByRole("dialog", { name: "Tasten" });
    fireEvent.keyDown(list, { key: "g" });
    fireEvent.keyDown(list, { key: "n" });
    expect(list).toBeVisible();
    expect(screen.queryByRole("heading", { level: 1, name: "Netzaufträge" })).toBeNull();
  });

  it("switches single keys off and remembers it, the palette stays", async () => {
    await home();
    await userEvent.keyboard("?");
    const list = await screen.findByRole("dialog", { name: "Tasten" });
    await userEvent.click(within(list).getByRole("checkbox", { name: "Einzelne Tasten verwenden" }));
    await userEvent.click(within(list).getByRole("button", { name: "Liste schließen" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await userEvent.keyboard("gn/");
    expect(screen.getByRole("heading", { level: 1, name: "Eingang" })).toBeVisible();
    expect(screen.getByRole("textbox", { name: "Kunden suchen" })).not.toHaveFocus();
    expect(localStorage.getItem("telco.desk.keys-off")).toBe("1");
    await userEvent.keyboard("{Control>}k{/Control}");
    expect(await screen.findByRole("dialog", { name: "Befehle" })).toBeVisible();
  });
});
