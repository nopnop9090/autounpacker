import { describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError, buildQuery, eventsUrl, normalizeBaseUrl } from "./client";

function fakeFetch(status: number, body: unknown, contentType = "application/json") {
  const calls: { url: string; init: RequestInit }[] = [];
  const fn = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
    calls.push({ url: String(url), init: init ?? {} });
    const text = body === undefined ? "" : typeof body === "string" ? body : JSON.stringify(body);
    return new Response(status === 204 ? null : text, { status, headers: { "Content-Type": contentType } });
  });
  return { fn: fn as unknown as typeof fetch, calls };
}

const conn = { url: "http://127.0.0.1:49152", token: "geheim" };

describe("Hilfsfunktionen", () => {
  it("buildQuery lässt leere Werte weg und kodiert Unicode", () => {
    expect(buildQuery({ a: 1, b: null, c: undefined, d: "", e: "测试 a&b" })).toBe("?a=1&e=%E6%B5%8B%E8%AF%95+a%26b");
    expect(buildQuery({})).toBe("");
  });
  it("normalizeBaseUrl", () => {
    expect(normalizeBaseUrl("127.0.0.1:7788")).toBe("http://127.0.0.1:7788");
    expect(normalizeBaseUrl("http://server:7788/api/v1/")).toBe("http://server:7788");
    expect(normalizeBaseUrl(" https://x.example/ ")).toBe("https://x.example");
  });
  it("eventsUrl nutzt ws und Token-Query", () => {
    expect(eventsUrl(conn)).toBe("ws://127.0.0.1:49152/api/v1/events?token=geheim");
    expect(eventsUrl({ url: "https://h", token: "a b" })).toBe("wss://h/api/v1/events?token=a%20b");
  });
});

describe("ApiClient", () => {
  it("setzt Bearer-Token, Pfad und JSON-Body", async () => {
    const f = fakeFetch(200, { reply: "ok", accepted: true });
    const api = new ApiClient(conn, f.fn);
    const r = await api.command({ cmd: "pause_all" });
    expect(r).toEqual({ reply: "ok", accepted: true });
    const call = f.calls[0]!;
    expect(call.url).toBe("http://127.0.0.1:49152/api/v1/command");
    expect(call.init.method).toBe("POST");
    expect((call.init.headers as Record<string, string>).Authorization).toBe("Bearer geheim");
    expect(call.init.body).toBe('{"cmd":"pause_all"}');
  });

  it("baut Abfragen für stats und search", async () => {
    const f = fakeFetch(200, { items: [], limit: 100, offset: 0, has_more: false });
    const api = new ApiClient(conn, f.fn);
    await api.stats({ kind: "input", id: "abc" }, { bucket: "day", tz_offset_minutes: 60, from_ms: null });
    expect(f.calls[0]!.url).toBe("http://127.0.0.1:49152/api/v1/stats?scope=input&id=abc&bucket=day&tz_offset_minutes=60");
    await api.search({ text: "测试 datei", min_size: 10, max_size: null });
    expect(f.calls[1]!.url).toContain("/db/search?text=");
    expect(f.calls[1]!.url).toContain("min_size=10");
    expect(f.calls[1]!.url).not.toContain("max_size");
  });

  it("wirft ApiError mit Code aus der Fehlerantwort", async () => {
    const f = fakeFetch(422, { error: "unbekannte Gruppe", code: "command_rejected" });
    const api = new ApiClient(conn, f.fn);
    await expect(api.command({ cmd: "delete_group", name: "x" })).rejects.toMatchObject({
      name: "ApiError",
      status: 422,
      code: "command_rejected",
      message: "unbekannte Gruppe",
    });
  });

  it("Netzwerkfehler werden zu status 0", async () => {
    const api = new ApiClient(conn, (async () => {
      throw new TypeError("Failed to fetch");
    }) as unknown as typeof fetch);
    const err = await api.health().catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).status).toBe(0);
    expect((err as ApiError).code).toBe("network");
  });

  it("204 liefert undefined, Export liefert Text, Import sendet text/plain", async () => {
    const del = fakeFetch(204, undefined);
    await expect(new ApiClient(conn, del.fn).deletePassword(7)).resolves.toBeUndefined();
    expect(del.calls[0]!.init.method).toBe("DELETE");

    const exp = fakeFetch(200, "a\n密码 三\n", "text/plain");
    await expect(new ApiClient(conn, exp.fn).exportPasswords()).resolves.toBe("a\n密码 三\n");

    const imp = fakeFetch(200, { added: 2, duplicates: 0, skipped_empty: 0 });
    await new ApiClient(conn, imp.fn).importPasswords("x\r\ny");
    const h = imp.calls[0]!.init.headers as Record<string, string>;
    expect(h["Content-Type"]).toContain("text/plain");
    expect(imp.calls[0]!.init.body).toBe("x\r\ny");
  });

  it("kodiert IDs in Pfaden", async () => {
    const f = fakeFetch(200, {});
    await new ApiClient(conn, f.fn).archive("a/b", 10, 20);
    expect(f.calls[0]!.url).toBe("http://127.0.0.1:49152/api/v1/db/archives/a%2Fb?files_limit=10&files_offset=20");
  });
});
