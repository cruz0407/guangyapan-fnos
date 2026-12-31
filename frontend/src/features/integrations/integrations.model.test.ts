import { describe, expect, it } from "vitest";
import {
  DISABLE_CONFIRM_TEXT,
  REJECT_CONFIRM_TEXT,
  REVOKE_CONFIRM_TEXT,
  decodeApproveResult,
  decodeClientsList,
  decodeIntegrationConfig,
  decodeIntegrationToggle,
  decodeRejectResult,
  decodeRequestsList,
  decodeRevokeResult,
  formatIntegrationRemaining,
  formatIntegrationTime,
  integrationBadgeText,
  integrationItemName,
} from "./model";

describe("integration model", () => {
  it("decodes config, toggle, requests and clients with strict validation", () => {
    expect(decodeIntegrationConfig({ enabled: true })).toBe(true);
    expect(decodeIntegrationConfig({ enabled: false })).toBe(false);
    expect(() => decodeIntegrationConfig({ enabled: "yes" })).toThrow(
      "联动接口配置格式异常",
    );
    expect(decodeIntegrationToggle({ success: true, enabled: true })).toBe(
      true,
    );
    expect(() => decodeIntegrationToggle({ success: true })).toThrow(
      "联动接口配置格式异常",
    );

    const requests = decodeRequestsList({
      requests: [
        {
          request_id: "pair-one",
          status: "pending",
          client_name: "JavSP",
          client_version: "2.1.0",
          source_ip: "192.168.1.9",
          proposed_dir: "/vol1/1000/media",
          created_at: 100,
          expires_at: 400,
          remaining_seconds: 120,
          approved_dir: null,
        },
        { request_id: "pair-two" },
      ],
    });
    expect(requests).toEqual([
      {
        request_id: "pair-one",
        client_name: "JavSP",
        client_version: "2.1.0",
        source_ip: "192.168.1.9",
        proposed_dir: "/vol1/1000/media",
        created_at: 100,
        remaining_seconds: 120,
      },
      {
        request_id: "pair-two",
        client_name: "",
        client_version: "",
        source_ip: "",
        proposed_dir: "",
        created_at: 0,
        remaining_seconds: 0,
      },
    ]);
    expect(() =>
      decodeRequestsList({ requests: [{ client_name: "x" }] }),
    ).toThrow("联动授权响应格式异常");
    expect(() => decodeRequestsList({ requests: "nope" })).toThrow(
      "联动授权响应格式异常",
    );
    expect(() =>
      decodeRequestsList({
        requests: [{ request_id: "a", created_at: "now" }],
      }),
    ).toThrow("联动授权响应格式异常");

    const clients = decodeClientsList({
      clients: [
        {
          client_id: "client-one",
          client_name: "JavSP",
          client_version: "2.0.0",
          source_ip: "192.168.1.8",
          approved_dir: "/vol1/1000/media",
          connected_at: 50,
          last_seen_at: 90,
        },
      ],
    });
    expect(clients[0]).toMatchObject({
      client_id: "client-one",
      connected_at: 50,
      last_seen_at: 90,
    });
    expect(() =>
      decodeClientsList({ clients: [{ client_name: "only" }] }),
    ).toThrow("联动授权响应格式异常");
  });

  it("validates approve, reject and revoke responses", () => {
    expect(() => decodeApproveResult({ status: "approved" })).not.toThrow();
    expect(() => decodeApproveResult({ status: "conflict" })).toThrow(
      "批准失败",
    );
    expect(() => decodeApproveResult(null)).toThrow("批准失败");
    expect(() => decodeRejectResult({ status: "rejected" })).not.toThrow();
    expect(() => decodeRejectResult({ status: "approved" })).toThrow(
      "拒绝失败",
    );
    expect(() =>
      decodeRevokeResult({ success: true, revoked: true }),
    ).not.toThrow();
    expect(() => decodeRevokeResult({ success: true, revoked: false })).toThrow(
      "断开失败",
    );
  });

  it("formats remaining time, timestamps, names and badges", () => {
    expect(formatIntegrationRemaining(45)).toBe("45 秒");
    expect(formatIntegrationRemaining(125)).toBe("2 分 5 秒");
    expect(formatIntegrationRemaining(-5)).toBe("0 秒");
    expect(formatIntegrationRemaining(Number.NaN)).toBe("0 秒");
    expect(formatIntegrationTime(0)).toBe("--");
    expect(formatIntegrationTime(Number.NaN)).toBe("--");
    expect(formatIntegrationTime(100)).not.toBe("--");
    expect(integrationItemName("JavSP", "2.1.0")).toBe("JavSP v2.1.0");
    expect(integrationItemName("", "")).toBe("JavSP");

    expect(
      integrationBadgeText({ enabled: false, requests: [], clients: [] }),
    ).toBe("未启用");
    expect(
      integrationBadgeText({
        enabled: true,
        requests: [
          {
            request_id: "a",
            client_name: "",
            client_version: "",
            source_ip: "",
            proposed_dir: "",
            created_at: 0,
            remaining_seconds: 0,
          },
        ],
        clients: [],
      }),
    ).toBe("待确认 1");
    expect(
      integrationBadgeText({
        enabled: true,
        requests: [],
        clients: [
          {
            client_id: "c",
            client_name: "",
            client_version: "",
            source_ip: "",
            approved_dir: "",
            connected_at: 0,
            last_seen_at: 0,
          },
        ],
      }),
    ).toBe("已连接 1");
    expect(
      integrationBadgeText({ enabled: true, requests: [], clients: [] }),
    ).toBe("未连接");
  });

  it("keeps the confirmation copy for destructive actions", () => {
    expect(DISABLE_CONFIRM_TEXT).toContain("不可用");
    expect(DISABLE_CONFIRM_TEXT).toContain(
      "已连接的客户端绑定与作业数据会保留",
    );
    expect(REJECT_CONFIRM_TEXT).toContain("拒绝");
    expect(REVOKE_CONFIRM_TEXT).toContain("重新配对");
  });
});
