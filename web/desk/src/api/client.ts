/**
 * The two services, reached through the edge at `/api/contractd` and `/api/billd`.
 * The edge adds the token; the page never holds one.
 */
import createClient from "openapi-fetch";
import type { paths as BilldPaths } from "./billd.gen";
import type { paths as ContractdPaths } from "./contractd.gen";

// `fetch` is looked up per call, so a test (or a service worker) can stand in for it.
const origin = globalThis.location?.origin ?? "";
const lookup = (request: Request) => globalThis.fetch(request);
export const contractd = createClient<ContractdPaths>({ baseUrl: `${origin}/api/contractd`, fetch: lookup });
export const billd = createClient<BilldPaths>({ baseUrl: `${origin}/api/billd`, fetch: lookup });

/** A service's refusal, as it said it (RFC 9457), or that it could not be reached. */
export class ApiError extends Error {
  constructor(
    readonly service: "contractd" | "billd",
    readonly status: number,
    readonly code: string,
    readonly detail: string,
    readonly fix?: string,
  ) {
    super(detail);
  }
}

type Answer = { data?: unknown; error?: unknown; response: Response };

/** The data of an answer, or an [`ApiError`] carrying the problem verbatim. */
export async function ok<T>(service: "contractd" | "billd", call: Promise<Answer>): Promise<T> {
  let answer: Answer;
  try {
    answer = await call;
  } catch {
    throw new ApiError(service, 0, "unreachable", `${service} antwortet nicht.`);
  }
  const { data, error, response } = answer;
  if (response.ok) return data as T;
  const p = (error ?? {}) as { code?: string; detail?: string; fix?: string };
  if (response.status === 502 || response.status === 504) {
    throw new ApiError(service, response.status, "unreachable", `${service} antwortet nicht.`);
  }
  throw new ApiError(
    service,
    response.status,
    p.code ?? String(response.status),
    p.detail ?? response.statusText,
    p.fix,
  );
}

/** A non-JSON answer (a bill's HTML) as text. */
export async function text(service: "contractd" | "billd", path: string): Promise<string> {
  let res: Response;
  try {
    res = await fetch(`/api/${service}${path}`);
  } catch {
    throw new ApiError(service, 0, "unreachable", `${service} antwortet nicht.`);
  }
  if (!res.ok) {
    const p = (await res.json().catch(() => ({}))) as { code?: string; detail?: string };
    throw new ApiError(service, res.status, p.code ?? String(res.status), p.detail ?? res.statusText);
  }
  return res.text();
}
