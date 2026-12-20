import { describe, expect, it } from "vitest";
import { t } from "./index";

describe("t", () => {
  it("setzt Platzhalter ein und wählt Ein-/Mehrzahl", () => {
    expect(t("log.count", { n: 1 })).toBe("1 Eintrag");
    expect(t("log.count", { n: 0 })).toBe("0 Einträge");
    expect(t("cl.result", { n: 3, bytes: "1 MB" })).toBe("3 Schritte, 1 MB");
    expect(t("cl.result", { n: 1, bytes: "39,4 KB" })).toBe("1 Schritt, 39,4 KB");
  });
  it("lässt unbekannte Platzhalter stehen", () => {
    expect(t("log.count", {})).toBe("{n} {n|Eintrag|Einträge}");
  });
});
