// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { i18n } from "../../i18n/i18n";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { useMediaImportOptions } from "./media-import-options";

const select = (key: string, options: string[]) => ({ key, control: { kind: "select", options } });

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listSettings", {
    status: "ok",
    data: [
      select("transcribe.lang", ["auto", "zh", "ja"]),
      select("realtime.translate_target_lang", ["zh", "en"]),
    ],
  });
});
afterEach(cleanup);

function Harness({ paths, done }: { paths: string[]; done: (value: unknown) => void }) {
  const ask = useMediaImportOptions();
  return <button data-testid="go" onClick={() => void ask(paths).then(done)} />;
}

async function open(paths: string[], media: string[]) {
  setCommandReply(
    "mediaImportOptions",
    media.map((path) => ({ path, lang: "auto", translate_to: null })),
  );
  const done = vi.fn();
  render(
    <ConfirmHost>
      <Harness paths={paths} done={done} />
    </ConfirmHost>,
  );
  await act(async () => {
    fireEvent.click(screen.getByTestId("go"));
  });
  return done;
}

const pick = (key: string, name: string, value: string) =>
  fireEvent.change(
    screen.getByRole("combobox", { name: i18n.t(`transcribe:importOptions.${key}`, { name }) }),
    { target: { value } },
  );

it("整批先设一遍，再单独改一个：只有那个文件不同", async () => {
  const done = await open(["/v/a.mp4", "/v/b.mp4"], ["/v/a.mp4", "/v/b.mp4"]);
  await waitFor(() => expect(screen.getAllByRole("option", { name: i18n.t("common:lang.ja") })).toHaveLength(3));
  const all = i18n.t("transcribe:importOptions.all");
  pick("langOf", all, "ja");
  pick("targetOf", all, "zh");
  pick("targetOf", "b.mp4", "");
  fireEvent.click(screen.getByText(i18n.t("transcribe:importOptions.start")));
  await waitFor(() =>
    expect(done).toHaveBeenCalledWith([
      { path: "/v/a.mp4", lang: "ja", translate_to: "zh" },
      { path: "/v/b.mp4", lang: "ja", translate_to: null },
    ]),
  );
});

it("只有一个音视频就不问；取消则整次导入作罢", async () => {
  const single = await open(["/v/a.mp4", "/v/b.docx"], ["/v/a.mp4"]);
  await waitFor(() => expect(single).toHaveBeenCalledWith([]));
  expect(screen.queryByRole("alertdialog")).toBeNull();
  cleanup();

  const cancelled = await open(["/v/a.mp4", "/v/b.mp4"], ["/v/a.mp4", "/v/b.mp4"]);
  fireEvent.click(screen.getByText(i18n.t("common:action.cancel")));
  await waitFor(() => expect(cancelled).toHaveBeenCalledWith(null));
});
