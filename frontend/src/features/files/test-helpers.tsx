import { QueryClientProvider } from "@tanstack/react-query";
import { render } from "@testing-library/react";
import type { ReactNode } from "react";
import { vi } from "vitest";
import { createClient } from "../../app/query";
import { Notifications } from "../../shared/ui";

// jsdom does not implement the native modal dialog methods used by the
// shared Dialog primitive. Provide the minimal stateful surface for tests.
if (typeof HTMLDialogElement !== "undefined") {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function showModal(
      this: HTMLDialogElement,
    ) {
      this.setAttribute("open", "");
    };
  }
  if (!HTMLDialogElement.prototype.close) {
    HTMLDialogElement.prototype.close = function close(
      this: HTMLDialogElement,
    ) {
      this.removeAttribute("open");
    };
  }
}

export function createTestClient(
  account: unknown = {
    is_logged_in: true,
    assets: { usedSpaceSize: 100, totalSpaceSize: 400, vipStatus: 1 },
  },
) {
  const client = createClient();
  client.setQueryData(["account"], account);
  return client;
}

export function renderWithClient(ui: ReactNode, client = createTestClient()) {
  return {
    client,
    ...render(
      <QueryClientProvider client={client}>
        <Notifications>{ui}</Notifications>
      </QueryClientProvider>,
    ),
  };
}

export interface FetchRecord {
  url: string;
  path: string;
  method: string;
  body: unknown;
  signal?: AbortSignal | null;
}

export type FetchRoute = (
  record: FetchRecord,
) => Response | undefined | Promise<Response | undefined>;

export function mockFetch(handler: FetchRoute) {
  const records: FetchRecord[] = [];
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url =
      typeof input === "string"
        ? input
        : input instanceof URL
          ? input.href
          : input.url;
    const parsed = new URL(url, "http://localhost");
    const body =
      typeof init?.body === "string" && init.body
        ? JSON.parse(init.body)
        : (init?.body ?? undefined);
    const record: FetchRecord = {
      url,
      path: parsed.pathname + parsed.search,
      method: init?.method ?? "GET",
      body,
      signal: init?.signal ?? null,
    };
    records.push(record);
    const result = await handler(record);
    if (!result)
      throw new Error(`Unexpected fetch ${record.method} ${record.path}`);
    return result;
  });
  vi.stubGlobal("fetch", fn);
  return { fn, records };
}

export function json(data: unknown, status = 200): Response {
  return Response.json(data, { status });
}
