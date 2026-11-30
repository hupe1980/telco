import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { render } from "@testing-library/react";
import { vi } from "vitest";
import { routes } from "../router";

/** An answer as the edge would give it: JSON, or text (a bill page). */
export type Answer = unknown | { text: string };

/** Answers by path, as the edge would; records every request. */
export function serve(answers: Record<string, Answer>) {
  const seen: string[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(input instanceof Request ? input.url : String(input), "http://desk.test");
      seen.push(url.pathname + url.search);
      const path = decodeURIComponent(url.pathname);
      const hit = Object.hasOwn(answers, path + url.search) ? path + url.search : path;
      if (!Object.hasOwn(answers, hit))
        return new Response(JSON.stringify({ code: "not-found", detail: "route not found" }), {
          status: 404,
          headers: { "content-type": "application/problem+json" },
        });
      const body = answers[hit];
      if (body && typeof body === "object" && "text" in body && typeof body.text === "string") {
        return new Response(body.text, { status: 200, headers: { "content-type": "text/html" } });
      }
      return new Response(JSON.stringify(body), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }),
  );
  return seen;
}

/** The Desk at `path`, as the router would show it. */
export function open(path: string) {
  const router = createRouter({
    routeTree: routes,
    history: createMemoryHistory({ initialEntries: [path] }),
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}
