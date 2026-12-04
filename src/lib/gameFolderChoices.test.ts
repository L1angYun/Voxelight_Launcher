// @vitest-environment node
import { describe, expect, it } from "vitest";
import { defaults } from "./launcher";
import { gameFolderChoices } from "./gameFolders";

describe("gameFolderChoices", () => {
  it("names unlabeled .minecraft folders by the folder that holds them", () => {
    const choices = gameFolderChoices({
      ...defaults,
      gameDirectory: "C:/Users/Me/AppData/Roaming/.minecraft",
      gameFolders: [
        { path: "C:/Users/Me/AppData/Roaming/.minecraft", label: "", active: true },
        { path: String.raw`D:\Games\HMCL\.minecraft`, label: "", active: false },
        { path: "E:/Packs/Survival", label: "", active: false },
        { path: "F:/Mine/.minecraft", label: "Main pack", active: false },
      ],
    });
    expect(choices.map((choice) => choice.label)).toEqual(["Roaming/.minecraft", "HMCL/.minecraft", "Survival", "Main pack"]);
  });
});
