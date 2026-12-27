// @vitest-environment happy-dom
/** 只有正文接收拖进来的文件（PRD-21-025）：拖到别处不许放，免得浏览器拿文件替换掉整个页面。 */

import { afterEach, expect, it } from "vitest";
import { blockStrayFileDrops } from "./stray-file-drops";

afterEach(() => document.body.replaceChildren());

function drag(type: "dragover" | "drop", types: string[], target: HTMLElement) {
  const event = Object.assign(new Event(type, { bubbles: true, cancelable: true }), { dataTransfer: { types, dropEffect: "copy" } });
  target.dispatchEvent(event);
  return { prevented: event.defaultPrevented, effect: event.dataTransfer.dropEffect };
}

it("文件拖到正文以外：不许放，松手也什么都不发生；拖文字照旧", () => {
  const stop = blockStrayFileDrops();
  const page = document.body.appendChild(document.createElement("div"));
  expect(drag("dragover", ["Files"], page)).toEqual({ prevented: true, effect: "none" });
  expect(drag("drop", ["Files"], page).prevented).toBe(true);
  expect(drag("dragover", ["text/plain"], page)).toEqual({ prevented: false, effect: "copy" });
  stop();
});

it("正文已经接下的不碰", () => {
  const stop = blockStrayFileDrops();
  const editor = document.body.appendChild(document.createElement("div"));
  editor.addEventListener("dragover", (event) => event.preventDefault());
  expect(drag("dragover", ["Files"], editor)).toEqual({ prevented: true, effect: "copy" });
  stop();
  expect(drag("drop", ["Files"], editor).prevented).toBe(false);
});
