import { describe, expect, it } from "vitest";
import { commentCommand, commentPreview, commentSource, effectiveComment } from "./comment";

describe("Archivkommentare", () => {
  it("Begleitdatei hat Vorrang vor eingebettetem Kommentar", () => {
    expect(effectiveComment({ comment_file: "eigen 测试", embedded_comment: "im Archiv" })).toBe("eigen 测试");
    expect(commentSource({ comment_file: "eigen", embedded_comment: "im Archiv" })).toBe("file");
    expect(effectiveComment({ comment_file: "  \n", embedded_comment: "im Archiv" })).toBe("im Archiv");
    expect(commentSource({ comment_file: null, embedded_comment: "im Archiv" })).toBe("embedded");
    expect(effectiveComment({ comment_file: null, embedded_comment: null })).toBeNull();
    expect(commentSource({ comment_file: null, embedded_comment: " " })).toBeNull();
  });

  it("Vorschau fasst Zeilen zusammen und kürzt", () => {
    expect(commentPreview("Zeile 1\r\n\r\nZeile 2  ")).toBe("Zeile 1 Zeile 2");
    const p = commentPreview("x".repeat(500), 20);
    expect(p).toHaveLength(20);
    expect(p.endsWith("…")).toBe(true);
  });

  it("leerer Text löscht", () => {
    expect(commentCommand({ id: "s1" }, "Hallo 世界\n")).toEqual({ cmd: "set_comment", set: "s1", text: "Hallo 世界\n" });
    expect(commentCommand({ id: "s1" }, "  \n ")).toEqual({ cmd: "set_comment", set: "s1", text: null });
    expect(commentCommand({ id: "s1" }, null)).toEqual({ cmd: "set_comment", set: "s1", text: null });
  });
});
