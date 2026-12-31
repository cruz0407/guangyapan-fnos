import { describe, expect, it } from "vitest";
import { computeHostScale } from "./hostViewport";

describe("computeHostScale (legacy watchHostViewport parity)", () => {
  it("compensates a desktop-width layout viewport fitted to a phone screen", () => {
    const scale = computeHostScale({
      touch: true,
      screenWidth: 390,
      screenHeight: 844,
      innerWidth: 980,
      devicePixelRatio: 3,
      mobileUserAgent: true,
    });
    expect(scale).toBeCloseTo(980 / 390, 5);
  });

  it("keeps normal phones, tablets and desktops at scale 1", () => {
    expect(
      computeHostScale({
        touch: true,
        screenWidth: 390,
        screenHeight: 844,
        innerWidth: 390,
        devicePixelRatio: 3,
        mobileUserAgent: true,
      }),
    ).toBe(1);
    expect(
      computeHostScale({
        touch: true,
        screenWidth: 768,
        screenHeight: 1024,
        innerWidth: 1024,
        devicePixelRatio: 2,
        mobileUserAgent: true,
      }),
    ).toBe(1);
    expect(
      computeHostScale({
        touch: false,
        screenWidth: 1440,
        screenHeight: 900,
        innerWidth: 1440,
        devicePixelRatio: 1,
        mobileUserAgent: false,
      }),
    ).toBe(1);
  });
});
