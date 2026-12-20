import { describe, expect, it } from "vitest";
import { looksWindows, normalizePath, pathProblem } from "./paths";

describe("normalizePath", () => {
  it("entfernt Anführungszeichen und Leerraum (Explorer „Als Pfad kopieren“)", () => {
    expect(normalizePath('"D:\\bad pw"')).toBe("D:\\bad pw");
    expect(normalizePath('  "D:\\bad pw"  \r\n')).toBe("D:\\bad pw");
    expect(normalizePath("'\\\\nas\\downloads\\test1 hier\\'")).toBe("\\\\nas\\downloads\\test1 hier\\");
    expect(normalizePath("„D:\\测试 archiv (1)“")).toBe("D:\\测试 archiv (1)");
    expect(normalizePath(' "/mnt/测试 archiv (1)" ')).toBe("/mnt/测试 archiv (1)");
    expect(normalizePath("")).toBe("");
  });
  it("entfernt unsichtbare Zeichen", () => {
    expect(normalizePath("\u202AD:\\bad pw")).toBe("D:\\bad pw");
    expect(normalizePath("\uFEFFD:\\x\u200B")).toBe("D:\\x");
  });
  it("Windows: Punkte/Leerzeichen am Komponentenende", () => {
    expect(normalizePath("D:\\bad pw \\x. \\y")).toBe("D:\\bad pw\\x\\y");
    expect(normalizePath("_password_unknown ", true)).toBe("_password_unknown");
    expect(normalizePath("D:\\a\\..\\b")).toBe("D:\\a\\..\\b");
    expect(normalizePath("D:/a. /b")).toBe("D:/a/b");
    expect(normalizePath("\\\\?\\D:\\x. ")).toBe("\\\\?\\D:\\x.");
    expect(normalizePath("/mnt/x./y")).toBe("/mnt/x./y");
  });
});

describe("pathProblem", () => {
  it("meldet ungültige Pfade", () => {
    expect(pathProblem("")).toBe("empty");
    expect(pathProblem("", { allowEmpty: true })).toBeNull();
    expect(pathProblem("D:\\a\nb")).toBe("control");
    expect(pathProblem('C:\\in\\"D:\\bad pw"')).toBe("chars");
    expect(pathProblem("D:\\a?b")).toBe("chars");
    expect(pathProblem("D:\\a\\b:c")).toBe("colon");
    expect(pathProblem("D:\\bad pw \\x")).toBe("trailing");
    expect(pathProblem("D:\\NUL\\x")).toBe("reserved");
    expect(pathProblem("D:\\com1.txt")).toBe("reserved");
  });
  it("akzeptiert gültige Pfade", () => {
    for (const ok of [
      "D:\\bad pw",
      "_password_unknown",
      "\\\\nas\\downloads\\test1 hier\\",
      "\\\\?\\C:\\x",
      "\\\\?\\UNC\\nas\\share\\x",
      "D:\\测试 archiv (1)",
      "D:\\console\\com10",
      "/mnt/a?b",
    ]) {
      expect(pathProblem(ok), ok).toBeNull();
    }
  });
  it("erkennt Windows-Pfade", () => {
    expect(looksWindows("C:\\x")).toBe(true);
    expect(looksWindows("\\\\srv\\x")).toBe(true);
    expect(looksWindows("/mnt/x")).toBe(false);
    expect(looksWindows("relativ")).toBe(false);
  });
});
