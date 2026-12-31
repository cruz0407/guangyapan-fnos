import { test, expect } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { blockExternalOrigins, startLoopback } from "./support/loopback";
import { createShellState, installShellRoutes } from "./support/shell-api";
import { settle } from "./support/parity";

// Paired legacy (`/legacy/`) vs React (`/`) touch evidence at 320/375/390/430:
// the expanded mobile row keeps every command inside the table, the grid keeps
// its cards, and each login tab renders only its own fields. Both sides use the
// same synthetic state and the same real debug binary.

const dir =
  process.env.WEB_V2_EVIDENCE_DIR || resolve("test-results/web-v2-evidence");
const shots = `${dir}/paired`;
const files = [
  { fileId: "f1", fileName: "a.mp4", resType: 1, fileSize: 123 },
  {
    fileId: "f2",
    fileName: "long-name-".repeat(11) + "archive.mkv",
    resType: 1,
    fileSize: 124,
  },
];
const tabs = ["Qr", "Sms", "Token"] as const;
const visibleFields = [0, 2, 2];

interface RowActions {
  sw: number;
  cw: number;
  scrollLeft: number;
  buttons: Array<{
    left: number;
    right: number;
    hit: boolean;
    inside: boolean;
  }>;
}

test("paired legacy and React mobile row actions, grid and login tabs", async ({
  browser,
}) => {
  test.setTimeout(180000);
  mkdirSync(shots, { recursive: true });
  const server = await startLoopback();
  try {
    for (const width of [320, 375, 390, 430]) {
      const rows: Record<string, RowActions> = {};
      for (const legacy of [true, false]) {
        const side = legacy ? "old" : "new";
        const page = await browser.newPage({
          hasTouch: true,
          isMobile: true,
          viewport: { width, height: 850 },
        });
        const external: string[] = [];
        await blockExternalOrigins(page, () => server.origin, external);
        await installShellRoutes(
          page,
          createShellState({
            strmEnabled: true,
            files: { list: files, total: files.length },
          }),
        );
        await page.goto(server.origin + (legacy ? "/legacy/" : "/"));
        const shot = async (name: string) => {
          await settle(page);
          await page.screenshot({
            path: `${shots}/${side}-${name}-${width}.png`,
            animations: "disabled",
          });
        };

        const more = page.locator("tbody .file-more").first();
        await more.tap();
        await settle(page);
        const row = await page
          .locator("#fileTableContainer")
          .evaluate((table): RowActions => {
            const box = table.getBoundingClientRect();
            return {
              sw: table.scrollWidth,
              cw: table.clientWidth,
              scrollLeft: table.scrollLeft,
              buttons: Array.from(
                table.querySelectorAll<HTMLButtonElement>(
                  "tr:first-child .actions-cell button",
                ),
                (button) => {
                  const r = button.getBoundingClientRect();
                  return {
                    left: Math.round(r.x),
                    right: Math.round(r.right),
                    hit: button.contains(
                      document.elementFromPoint(
                        r.x + r.width / 2,
                        r.y + r.height / 2,
                      ),
                    ),
                    inside: r.x >= box.x && r.right <= box.right,
                  };
                },
              ),
            };
          });
        rows[side] = row;
        writeFileSync(
          `${shots}/${side}-${width}-actions.json`,
          JSON.stringify(row),
        );
        expect(row.sw, `${side} ${width} inner width`).toBe(row.cw);
        expect(row.scrollLeft, `${side} ${width} scrollLeft`).toBe(0);
        expect(row.buttons, `${side} ${width} commands`).toHaveLength(7);
        for (const [i, button] of row.buttons.entries())
          expect(button, `${side} ${width} command ${i}`).toMatchObject({
            hit: true,
            inside: true,
          });
        await shot("expanded");

        await more.tap();
        await expect(
          page.locator("tbody tr").first().locator(".actions-cell"),
        ).toBeHidden();
        await page.locator(".toolbar-right button[title*=缩略]").tap();
        await page.locator("#fileGridContainer").waitFor();
        await shot("grid");

        await page.locator("#mobileAccountToggle").tap();
        await page.getByRole("button", { name: /切换\/重新登录/ }).tap();
        const dialog = page.locator("[role=dialog]:visible").last();
        await expect(dialog).toBeVisible();
        for (const [i, tab] of tabs.entries()) {
          await (
            legacy
              ? dialog.locator(`#tabLogin${tab}`)
              : dialog.getByRole("tab").nth(i)
          ).tap();
          await settle(page);
          await shot(tab);
          const controls = await dialog.evaluate((el) =>
            Array.from(
              el.querySelectorAll<HTMLElement>("button,input,textarea"),
            )
              .filter((control) => control.getBoundingClientRect().width > 0)
              .map((control) => {
                const r = control.getBoundingClientRect();
                return {
                  label:
                    control.innerText || control.getAttribute("aria-label"),
                  hit: control.contains(
                    document.elementFromPoint(
                      r.x + r.width / 2,
                      r.y + r.height / 2,
                    ),
                  ),
                  field:
                    control.tagName === "INPUT" ||
                    control.tagName === "TEXTAREA",
                };
              }),
          );
          expect(
            controls.filter((control) => control.field),
            `${side} ${width} ${tab} visible fields`,
          ).toHaveLength(visibleFields[i]!);
          if (!legacy)
            for (const control of controls)
              expect(control, `${width} ${tab} ${control.label}`).toMatchObject(
                {
                  hit: true,
                },
              );
        }
        expect(external, `${side} ${width} external requests`).toEqual([]);
        await page.close();
      }
      const oldRow = rows.old!;
      const newRow = rows.new!;
      expect(newRow.cw, `${width} table width`).toBe(oldRow.cw);
      for (const [i, oldButton] of oldRow.buttons.entries()) {
        const newButton = newRow.buttons[i]!;
        expect(Math.abs(newButton.left - oldButton.left)).toBeLessThanOrEqual(
          1,
        );
        expect(Math.abs(newButton.right - oldButton.right)).toBeLessThanOrEqual(
          1,
        );
      }
    }
  } finally {
    await server.cleanup();
  }
});
