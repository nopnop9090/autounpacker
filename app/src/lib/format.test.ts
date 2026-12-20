import { describe, expect, it } from "vitest";
import {
  baseName,
  eta,
  formatBytes,
  formatDuration,
  formatPercent,
  formatRate,
  formatRelative,
  isUncPath,
  parseBytes,
  parseRate,
  parseSeconds,
  shortHash,
} from "./format";

describe("formatBytes", () => {
  it("formatiert 1024-basiert mit deutschem Komma", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1023)).toBe("1.023 B");
    expect(formatBytes(1536)).toBe("1,5 KB");
    expect(formatBytes(10 * 1024 ** 2)).toBe("10 MB");
    expect(formatBytes(1.25 * 1024 ** 3)).toBe("1,3 GB");
    expect(formatBytes(2 * 1024 ** 4)).toBe("2 TB");
    expect(formatBytes(null)).toBe("–");
  });
});

describe("parseBytes", () => {
  it("versteht Einheiten, Komma und Leerzeichen", () => {
    expect(parseBytes("512")).toBe(512);
    expect(parseBytes("10 MB")).toBe(10 * 1024 ** 2);
    expect(parseBytes("1,5g")).toBe(1.5 * 1024 ** 3);
    expect(parseBytes("2 GiB")).toBe(2 * 1024 ** 3);
    expect(parseBytes(" 4 tb ")).toBe(4 * 1024 ** 4);
  });
  it("leer = null, ungültig = undefined", () => {
    expect(parseBytes("")).toBeNull();
    expect(parseBytes("   ")).toBeNull();
    expect(parseBytes("zehn")).toBeUndefined();
    expect(parseBytes("10 XB")).toBeUndefined();
  });
  it("Rundreise formatBytes → parseBytes", () => {
    for (const n of [1024, 5 * 1024 ** 2, 3 * 1024 ** 3]) expect(parseBytes(formatBytes(n, 2))).toBe(n);
  });
});

describe("Raten", () => {
  it("formatiert und liest MB/s", () => {
    expect(formatRate(20 * 1024 ** 2)).toBe("20 MB/s");
    expect(formatRate(null)).toBe("unbegrenzt");
    expect(formatRate(0, "∞")).toBe("∞");
    expect(parseRate("20 MB/s")).toBe(20 * 1024 ** 2);
    expect(parseRate("5m/s")).toBe(5 * 1024 ** 2);
    expect(parseRate("1,5 GB/sek")).toBe(1.5 * 1024 ** 3);
    expect(parseRate("")).toBeNull();
  });
});

describe("Zeiten", () => {
  it("formatDuration", () => {
    expect(formatDuration(850)).toBe("850 ms");
    expect(formatDuration(12_000)).toBe("12 s");
    expect(formatDuration(200_000)).toBe("3 min 20 s");
    expect(formatDuration(2 * 3_600_000 + 5 * 60_000)).toBe("2 h 05 min");
    expect(formatDuration(-1)).toBe("–");
  });
  it("parseSeconds", () => {
    expect(parseSeconds("30")).toBe(30);
    expect(parseSeconds("5m")).toBe(300);
    expect(parseSeconds("2 h")).toBe(7200);
    expect(parseSeconds("1d")).toBe(86400);
    expect(parseSeconds("1,5h")).toBe(5400);
    expect(parseSeconds("")).toBeNull();
    expect(parseSeconds("bald")).toBeUndefined();
  });
  it("formatRelative", () => {
    const now = 1_766_158_241_000;
    expect(formatRelative(null, now)).toBe("nie");
    expect(formatRelative(now - 10_000, now)).toBe("gerade eben");
    expect(formatRelative(now - 5 * 60_000, now)).toBe("vor 5 min");
    expect(formatRelative(now - 3 * 3_600_000, now)).toBe("vor 3 h");
    expect(formatRelative(now - 86_400_000, now)).toBe("gestern");
  });
  it("eta", () => {
    expect(eta(50, 100, 10)).toBe(5000);
    expect(eta(50, null, 10)).toBeNull();
    expect(eta(100, 100, 10)).toBeNull();
    expect(eta(50, 100, 0)).toBeNull();
  });
});

describe("Sonstiges", () => {
  it("formatPercent und shortHash", () => {
    expect(formatPercent(0.6666)).toBe("66,7 %");
    expect(formatPercent(null)).toBe("–");
    expect(shortHash("af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262")).toBe("af1349b9f5f9…");
  });
  it("baseName mit Unicode, Leerzeichen und UNC", () => {
    expect(baseName("\\\\nas\\downloads\\test1 hier\\")).toBe("test1 hier");
    expect(baseName("D:\\eingang\\测试 archiv (1).part01.rar")).toBe("测试 archiv (1).part01.rar");
    expect(baseName("/srv/daten/ordner")).toBe("ordner");
  });
  it("isUncPath", () => {
    expect(isUncPath("\\\\nas\\downloads\\test1 hier")).toBe(true);
    expect(isUncPath("\\\\?\\C:\\x")).toBe(false);
    expect(isUncPath("M:\\irgendwo")).toBe(false);
  });
});
