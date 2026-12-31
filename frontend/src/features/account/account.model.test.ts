import { afterEach, describe, expect, it, vi } from "vitest";
import {
  accountDescription,
  accountDisplayName,
  accountRightsStatusText,
  decodeAccountProfile,
  decodeAccountRightsFailure,
  decodeDeviceCode,
  decodeDevicePoll,
  decodeLogout,
  decodeSmsLogin,
  decodeSmsSend,
  decodeTokenLogin,
  decodeWebPasswordResult,
  formatAccountRightValue,
  formatAccountRightsField,
  formatBytes,
  formatRightsBytes,
  isLoggedInProfile,
  isRightsReportedValue,
  normalizePhoneDigits,
  normalizeSmsCode,
  unavailableRights,
  validatePasswordChange,
  validatePasswordDisable,
  ACCOUNT_RIGHTS_FIELDS,
} from "./model";
import { fetchAccountRights } from "./api";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("account profile and rights formatting", () => {
  it("decodes profile and applies the legacy login predicate", () => {
    const profile = decodeAccountProfile({
      is_logged_in: true,
      name: "合成用户",
      nickname: "alias",
      rights: { status: "ok", reported: true },
      assets: { usedSpaceSize: 1 },
    });
    expect(isLoggedInProfile(profile)).toBe(true);
    expect(accountDisplayName(profile)).toBe("合成用户");
    expect(accountDescription(profile)).toContain("当前已登录账号【合成用户】");
    expect(profile.assets).toEqual({ usedSpaceSize: 1 });

    const nameOnly = decodeAccountProfile({ is_logged_in: true });
    expect(isLoggedInProfile(nameOnly)).toBe(false);
    expect(accountDisplayName(nameOnly)).toBe("未登录");

    const loggedOut = decodeAccountProfile({
      is_logged_in: false,
      name: "未登录",
    });
    expect(isLoggedInProfile(loggedOut)).toBe(false);
    expect(accountDescription(loggedOut)).toBe(
      "当前未登录账号。请点击下方按钮扫码登录。",
    );
    expect(() => decodeAccountProfile({ is_logged_in: "yes" })).toThrow(
      "账号信息格式异常",
    );
    expect(() => decodeAccountProfile(null)).toThrow("账号信息格式异常");
  });

  it("formats reported, unknown and partial rights without inventing zero", () => {
    expect(isRightsReportedValue({ reported: false, total: 0 })).toBe(false);
    expect(isRightsReportedValue({ reported: null, total: 0 })).toBe(false);
    expect(isRightsReportedValue({ reported: true, total: 0 })).toBe(true);
    expect(isRightsReportedValue(null)).toBe(false);

    const space = formatAccountRightValue(
      {
        reported: true,
        total: "20000000000000000000",
        used: "1048576",
        remaining: "19999999999895147744",
      },
      "space",
    );
    expect(space).toContain("总量 20000000000000000000 B");
    expect(space).toContain("已用 1.00 MB");
    expect(space).toContain("剩余 19999999999895147744 B");

    expect(formatRightsBytes(0)).toBe("0 B");
    expect(formatRightsBytes("2048")).toBe("2.00 KB");
    expect(formatRightsBytes("-5")).toBe("-5 B");
    expect(formatRightsBytes("not-a-number")).toBe("not-a-number");
    expect(formatRightsBytes("")).toBe("未提供");
    expect(formatBytes(1024)).toBe("1.00 KB");
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(Number.NaN)).toBe("--");

    expect(formatAccountRightValue(null, "traffic")).toBe("未提供");
    expect(
      formatAccountRightValue({ reported: false, total: 0 }, "traffic"),
    ).toBe("未提供");
    expect(formatAccountRightValue(["a", "", null, "b"], "space")).toBe("a、b");
    expect(
      formatAccountRightValue(
        { reported: true, active: true, expire_time: 1767225600 },
        "membership",
      ),
    ).toMatch(/会员已生效 \(\d{4}-\d{2}-\d{2}\)/);
    expect(
      formatAccountRightValue({ active: false, status: 2 }, "membership"),
    ).toBe("普通用户 (状态 2)");
    expect(
      formatAccountRightValue(
        { reported: true, upload: true, share: false },
        "capabilities",
      ),
    ).toBe("upload: 支持 · share: 不支持");
    expect(
      formatAccountRightValue({ reported: true, nested: 1 }, "capabilities"),
    ).toBe("nested: 1");
    expect(formatAccountRightValue({}, "capabilities")).toBe("未提供");
    expect(formatAccountRightValue({ foo: "bar" }, "capabilities")).toBe(
      "foo: bar",
    );
    expect(formatAccountRightValue({ a: "x" }, "membership")).toBe("a: x");
    expect(formatAccountRightValue({}, "membership")).toBe("已提供");
    expect(
      formatAccountRightValue({ a: "1", b: "2", c: "3", d: "4" }, "membership"),
    ).toBe("a: 1 · b: 2 · c: 3");
    expect(formatAccountRightValue(true, "capabilities")).toBe("true");
  });

  it("maps rights statuses and hides fields for unavailable states", () => {
    expect(accountRightsStatusText(null)).toBe("权益信息：未提供");
    expect(accountRightsStatusText({ status: "not_logged_in" })).toBe(
      "权益信息：未登录，无法获取",
    );
    expect(accountRightsStatusText({ status: "unauthorized" })).toBe(
      "权益信息：登录状态已失效，请重新登录",
    );
    expect(accountRightsStatusText({ status: "unavailable" })).toBe(
      "权益信息：接口暂不可用，未知项显示为未提供",
    );
    expect(accountRightsStatusText({ status: "partial" })).toBe(
      "权益信息：部分接口暂不可用，未知项显示为未提供",
    );
    expect(accountRightsStatusText({ status: "ok", reported: false })).toBe(
      "权益信息：云端未提供权益数据",
    );
    expect(accountRightsStatusText({ status: "ok", reported: true })).toBe(
      "权益信息：已同步",
    );
    expect(accountRightsStatusText({ status: "ok" }, true)).toBe(
      "权益信息：加载中...",
    );

    const rights = {
      status: "ok",
      reported: true,
      space: { reported: true, total: "1000", used: "250", remaining: "750" },
      upload_traffic: null,
      high_speed_download_traffic: null,
      membership: null,
      capabilities: null,
    };
    expect(
      formatAccountRightsField(rights, ACCOUNT_RIGHTS_FIELDS[0]),
    ).toContain("1000");
    expect(formatAccountRightsField(rights, ACCOUNT_RIGHTS_FIELDS[1])).toBe(
      "未提供",
    );
    expect(
      formatAccountRightsField(
        { status: "not_logged_in", space: { total: 1 } },
        ACCOUNT_RIGHTS_FIELDS[0],
      ),
    ).toBe("未提供");
    expect(formatAccountRightsField(null, ACCOUNT_RIGHTS_FIELDS[0])).toBe(
      "未提供",
    );
    expect(unavailableRights("unavailable", "x")).toMatchObject({
      status: "unavailable",
      reported: false,
      space: null,
    });
  });

  it("maps rights fetch failures to explicit unknown states", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Response.json({ error: "需要验证" }, { status: 401 })),
    );
    const unauthorized = await fetchAccountRights();
    expect(unauthorized.status).toBe("not_logged_in");
    expect(unauthorized.space).toBeNull();

    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        Response.json({ error: "云端不可用" }, { status: 500 }),
      ),
    );
    const unavailable = await fetchAccountRights();
    expect(unavailable.status).toBe("unavailable");
    expect(unavailable.membership).toBeNull();

    const partial = decodeAccountRightsFailure(
      200,
      {
        status: "partial",
        reported: true,
        space: { reported: true, total: "10" },
      },
      "x",
    );
    expect(partial.status).toBe("partial");
    expect(partial.space).toEqual({ reported: true, total: "10" });
  });
});

describe("auth payload decoders and validators", () => {
  it("validates device code, poll statuses and token semantics", () => {
    expect(
      decodeDeviceCode({
        device_code: "dev",
        verification_uri_complete: "https://example.invalid/login?code=1",
        interval: 1,
      }),
    ).toEqual({
      deviceCode: "dev",
      authUrl: "https://example.invalid/login?code=1",
      interval: 2,
    });
    expect(() => decodeDeviceCode({ error: "授权服务不可用" })).toThrow(
      "授权服务不可用",
    );
    expect(decodeDevicePoll({ status: "pending" })).toEqual({
      status: "pending",
      error: "",
    });
    expect(decodeDevicePoll({ status: "slow_down" }).status).toBe("slow_down");
    expect(
      decodeDevicePoll({ status: "expired", error: "二维码已过期" }),
    ).toEqual({
      status: "expired",
      error: "二维码已过期",
    });
    expect(
      decodeDevicePoll({ status: "denied", error: "用户已取消" }).status,
    ).toBe("denied");
    expect(decodeDevicePoll({ status: "failed" }).error).toBe(
      "扫码登录失败，请重试",
    );
    expect(decodeDevicePoll({ status: "unexpected" }).status).toBe("pending");
    expect(() => decodeDevicePoll({})).toThrow("登录状态响应格式异常");
  });

  it("validates sms, token, logout and web password responses", () => {
    expect(
      decodeSmsSend({ status: "success", verification_id: "vid" }),
    ).toEqual({
      verificationId: "vid",
      isUser: true,
    });
    expect(
      decodeSmsSend({
        status: "success",
        verification_id: "vid",
        is_user: false,
      }).isUser,
    ).toBe(false);
    expect(() =>
      decodeSmsSend({ status: "failed", error: "发送失败" }),
    ).toThrow("发送失败");
    expect(() =>
      decodeSmsLogin({ status: "failed", error: "验证码错误" }),
    ).toThrow("验证码错误");
    expect(() => decodeSmsLogin({ status: "success" })).not.toThrow();
    expect(() => decodeTokenLogin({ status: "success" })).not.toThrow();
    expect(() => decodeTokenLogin({ code: 0 })).not.toThrow();
    expect(() =>
      decodeTokenLogin({ status: "failed", error: "Token 验证失败" }),
    ).toThrow("Token 验证失败");
    expect(() => decodeLogout({ code: 0, msg: "已退出登录" })).not.toThrow();
    expect(() => decodeLogout({ status: "failed", error: "退出失败" })).toThrow(
      "退出失败",
    );
    expect(
      decodeWebPasswordResult({
        success: true,
        enabled: true,
        session_token: "tok",
      }),
    ).toEqual({
      enabled: true,
      sessionToken: "tok",
    });
    expect(() =>
      decodeWebPasswordResult({ success: false, error: "当前密码输入错误" }),
    ).toThrow("当前密码输入错误");
  });

  it("validates web password form input and normalizes digits", () => {
    expect(validatePasswordChange(true, "", "abcd", "abcd")).toEqual({
      ok: false,
      field: "current",
      message: "请先输入当前访问密码以验证身份",
    });
    expect(validatePasswordChange(false, "", "abc", "abc")).toEqual({
      ok: false,
      field: "new",
      message: "新访问密码长度不能少于 4 位字符",
    });
    expect(validatePasswordChange(false, "", "abcd", "abce")).toEqual({
      ok: false,
      field: "confirm",
      message: "两次输入的新访问密码不一致，请检查",
    });
    expect(validatePasswordChange(false, "", "abcd", "abcd")).toEqual({
      ok: true,
      newPassword: "abcd",
    });
    expect(validatePasswordDisable("")).toMatchObject({
      ok: false,
      field: "current",
    });
    expect(validatePasswordDisable("old")).toEqual({
      ok: true,
      newPassword: "",
    });
    expect(normalizePhoneDigits("1a3-8013 8000x")).toBe("1380138000");
    expect(normalizeSmsCode("12ab34567")).toBe("123456");
  });
});
