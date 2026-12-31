// @vitest-environment happy-dom
import { fireEvent, render as mount, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { isValidElement } from "react";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { AnswerSegments, ChatMarkdown } from "./ChatMarkdown";
import {
  chatSourcesLayout,
  citationTextRenderer,
  semanticNoticeKey,
  sourceHoverTitle,
} from "./ChatSources";
import type { RetrievalSourceDto } from "../../ipc/bindings";
import { onePerNote } from "../../lib/one-per-note";

/** 取词桩：只回声 key 与参数，断言看的是「取了哪一句」而不是具体译文。 */
const t = (key: string, params?: Record<string, unknown>) =>
  params ? `${key}:${JSON.stringify(params)}` : key;

function source(index: number, title: string, draft = false): RetrievalSourceDto {
  return {
    index,
    path: `Notes/${title}.md`,
    title,
    note_type: "note",
    source_material: false,
    draft,
    snippet: `${title} 的摘录`,
    page: null,
    anchor: { heading_path: [], quote: "", prefix: "", suffix: "", line_hint: 1, source_hash: "" },
  };
}

describe("citationTextRenderer", () => {
  it("无出处时不接管渲染（返回 null 即走默认原样文本）", () => {
    const render = citationTextRenderer([], vi.fn(), t);
    expect(render("依据 [1] 如此", 0)).toBeNull();
  });

  it("已下发的编号变成可点角标", () => {
    const onOpen = vi.fn();
    const render = citationTextRenderer([source(1, "甲")], onOpen, t);
    const node = render("结论如此 [1]。", 0);
    expect(isValidElement(node)).toBe(true);
  });

  it("模型编出的不存在编号不做成角标——点了什么都没有的按钮正是过度信任的来源", () => {
    const render = citationTextRenderer([source(1, "甲")], vi.fn(), t);
    // 只有 [9]：一个都认不出，交回默认渲染，`[9]` 原样呈现。
    expect(render("依据 [9] 如此", 0)).toBeNull();
  });

  it("混合时只角标化认得的那个", () => {
    const render = citationTextRenderer([source(2, "乙")], vi.fn(), t);
    const node = render("先 [9] 后 [2]", 0);
    expect(isValidElement(node)).toBe(true);
    const children = (node as { props: { children: unknown[] } }).props.children;
    // `[9]` 留在文本里、`[2]` 成为元素——如实呈现模型说了什么。
    expect(children.some((c) => typeof c === "string" && c.includes("[9]"))).toBe(true);
    expect(children.some((c) => isValidElement(c))).toBe(true);
  });

  it("经过真正的 Markdown 渲染仍是可点角标（`[1]` 不能被当成没有目标的链接吃掉方括号）", () => {
    const onOpen = vi.fn();
    const sources = [source(1, "甲"), source(2, "乙")];
    mount(
      <ChatMarkdown
        content={"押金两个月（[1]）。\n\n- **免租期** 二十天 [1][2]"}
        renderText={citationTextRenderer(sources, onOpen, t)}
      />,
    );
    const markers = screen.getAllByRole("button", { name: /^sources\.marker:/u });
    expect(markers.map((marker) => marker.textContent)).toEqual(["1", "1", "2"]);
    fireEvent.click(markers[2]);
    expect(onOpen).toHaveBeenCalledWith(sources[1]);
  });

  it("不含方括号的文本走快速路径", () => {
    const render = citationTextRenderer([source(1, "甲")], vi.fn(), t);
    expect(render("普通文本", 0)).toBeNull();
  });
});

describe("有依据与模型补充交错的回答", () => {
  it("补充各自成块、标明身份且不出角标，后面的有依据段不在块里，列表接着原来的号数", async () => {
    const { container } = mount(
      await withI18n(
        <AnswerSegments
          segments={[
            { kind: "model_supplement", markdown: "先说结论。" },
            { kind: "knowledge_evidence", markdown: "1. 依据一 [1]" },
            { kind: "model_supplement", markdown: "2. 插一句 [1]" },
            { kind: "knowledge_evidence", markdown: "3. 依据二 [1]" },
          ]}
          renderText={citationTextRenderer([source(1, "甲")], vi.fn(), t)}
        />,
      ),
    );
    const answer = within(container);
    const blocks = answer.getAllByRole("group", { name: "模型补充 · 未由知识库支持" });
    expect(blocks).toHaveLength(2);
    expect(blocks[0].textContent).toContain("先说结论。");
    expect(blocks[1].textContent).toContain("插一句 [1]");
    expect(blocks.some((block) => block.textContent?.includes("依据"))).toBe(false);
    expect(answer.getAllByRole("button", { name: /^sources\.marker:/u })).toHaveLength(2);
    // 号数由样式照 `value` 显示（`.luna-markdown ol > li::before`），所以断言落在每一项上。
    expect(answer.getAllByRole("listitem").map((item) => (item as HTMLLIElement).value)).toEqual([
      1, 2, 3,
    ]);
  });
});

describe("角标与芯片的编号空间分工", () => {
  it("角标用检索全集、芯片用被引用子集——两者混同会让流式期间的角标点不动", () => {
    // 检索到 3 篇（全集），回答只引用了第 2 篇（子集）。模型也可能提到 [1] 或 [3]，
    // 那两个角标同样必须可点：编号空间是本轮**下发过**的全部出处。
    const all = [source(1, "甲"), source(2, "乙"), source(3, "丙")];
    const render = citationTextRenderer(all, vi.fn(), t);
    for (const marker of ["[1]", "[2]", "[3]"]) {
      expect(isValidElement(render(`依据 ${marker} 如此`, 0))).toBe(true);
    }
    // 超出全集的编号仍然不做成角标。
    expect(render("依据 [4] 如此", 0)).toBeNull();
  });
});

describe("onePerNote", () => {
  it("一篇给出几段依据时，候选清单只列一次、篇数按篇算", () => {
    const sources = [source(1, "甲"), source(2, "甲"), source(3, "乙")];
    expect(onePerNote(sources).map((item) => item.index)).toEqual([1, 3]);
  });
});

describe("chatSourcesLayout（PRD-16-011：归档重载必须恢复出处芯片）", () => {
  it("会话运行期：透明行与芯片都在", () => {
    const retrieval = {
      scanned: 11,
      sources: [source(1, "甲")],
      include_chat: false,
      exclude_drafts: false,
      excluded: [],
      truncated: false,
      semantic: "ready" as const,
      failed: false,
      withheld_local_only: false,
      space: null,
      entire_library: false,
      strict: false,
      outside: false,
    };
    expect(chatSourcesLayout(retrieval, [source(1, "甲")])).toEqual({
      transparency: true,
      chips: true,
    });
  });

  it("归档重载：透明信息没入过档，但芯片必须照常渲染", () => {
    // 反向验证：把两者并回一个 `if (!retrieval) return null`，这一条会变成 chips:false。
    expect(chatSourcesLayout(null, [source(1, "甲")])).toEqual({
      transparency: false,
      chips: true,
    });
  });

  it("两样都没有才整块不渲染", () => {
    expect(chatSourcesLayout(null, [])).toEqual({ transparency: false, chips: false });
  });
});

describe("「来自记录」标注（PRD-16-041 / ADR-086）", () => {
  it("记录态出处的 hover 前缀「来自记录」——芯片与角标共用这一份口径", () => {
    expect(sourceHoverTitle(source(1, "草稿", true), t)).toBe(
      'sources.draftSnippet:{"snippet":"草稿 的摘录"}',
    );
  });

  it("知识态出处原样给摘录，不多说一个字", () => {
    expect(sourceHoverTitle(source(1, "定稿"), t)).toBe("定稿 的摘录");
  });
});

describe("语义状态提示（PRD-16-029：降级要看得见）", () => {
  it("正常与用户自己关掉时不提示", () => {
    expect(semanticNoticeKey("ready")).toBeNull();
  });

  it("没向量 / 没装模型 / 本次失败各给一句，不并成一个「不可用」", () => {
    expect(semanticNoticeKey("no_vectors")).toBe("sources.semantic.no_vectors");
    expect(semanticNoticeKey("not_installed")).toBe("sources.semantic.not_installed");
    expect(semanticNoticeKey("query_failed")).toBe("sources.semantic.query_failed");
    expect(semanticNoticeKey("building")).toBe("sources.semantic.building");
  });
});
