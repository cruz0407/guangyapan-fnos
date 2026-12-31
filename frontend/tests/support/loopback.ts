import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { once } from "node:events";
import type { Page } from "@playwright/test";

export interface Loopback {
  origin: string;
  cleanup: () => Promise<void>;
}

/**
 * Starts the real debug binary in a throw-away directory with an empty
 * synthetic config on a random loopback port. No NAS config, account or
 * external service is contacted.
 */
export async function startLoopback(): Promise<Loopback> {
  const cwd = mkdtempSync(join(tmpdir(), "gy-web-integration-"));
  const binary = resolve(
    "../target/debug/guangyapan-rs" +
      (process.platform === "win32" ? ".exe" : ""),
  );
  const child = spawn(binary, [], {
    cwd,
    env: {
      ...process.env,
      CONFIG_PATH: join(cwd, "config.json"),
      BIND_ADDR: "127.0.0.1",
      PORT: "0",
      TRIM_PKGVAR: cwd,
    },
    stdio: ["ignore", "ignore", "pipe"],
  });
  const cleanup = async () => {
    if (child.exitCode === null && child.pid) {
      const closed = once(child, "close");
      child.kill();
      await closed;
    }
    rmSync(cwd, { recursive: true, force: true, maxRetries: 3 });
  };
  const origin = await new Promise<string>((ready, fail) => {
    let output = "";
    child.on("error", fail);
    child.on("exit", () => fail(new Error("Rust server exited")));
    child.stderr.on("data", (chunk) => {
      output += chunk;
      const match = output.match(/Web listening on (127\.0\.0\.1:\d+)/);
      if (match) ready("http://" + match[1]);
    });
  });
  return { origin, cleanup };
}

/** Records and blocks every non-loopback request (no hidden external calls). */
export async function blockExternalOrigins(
  page: Page,
  getOrigin: () => string,
  external: string[],
): Promise<void> {
  await page.route("**/*", (route) => {
    const url = new URL(route.request().url());
    if (
      url.origin !== getOrigin() &&
      url.protocol !== "blob:" &&
      url.protocol !== "data:"
    ) {
      external.push(url.origin);
      return route.abort();
    }
    return route.continue();
  });
}

/** Benign same-origin API stubs for endpoints a spec does not focus on. */
export function jsonBody(body: unknown, status = 200) {
  return {
    status,
    contentType: "application/json; charset=utf-8",
    body: JSON.stringify(body),
  };
}
