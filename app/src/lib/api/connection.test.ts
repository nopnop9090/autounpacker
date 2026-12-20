import { describe, expect, it } from "vitest";
import { connectionFromParams, loadStored } from "./connection";

describe("connectionFromParams", () => {
  it("liest api/url und token aus Query oder Hash", () => {
    expect(connectionFromParams("?api=127.0.0.1:7788&token=t1")).toEqual({ url: "http://127.0.0.1:7788", token: "t1" });
    expect(connectionFromParams("#url=http://srv:1/api/v1&token=t2")).toEqual({ url: "http://srv:1", token: "t2" });
    expect(connectionFromParams("?api=x")).toBeNull();
    expect(connectionFromParams("")).toBeNull();
  });
});

describe("loadStored", () => {
  it("liest gespeicherte Verbindung robust", () => {
    expect(loadStored({ getItem: () => JSON.stringify({ url: "http://a", token: "b" }) })).toEqual({ url: "http://a", token: "b" });
    expect(loadStored({ getItem: () => "kaputt{" })).toBeNull();
    expect(loadStored({ getItem: () => JSON.stringify({ url: "http://a" }) })).toBeNull();
    expect(loadStored({ getItem: () => null })).toBeNull();
  });
});
