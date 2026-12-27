#!/usr/bin/env python3
"""设置注册表一致性校验（注册表 ↔ 双语文案 ↔ 读取它的代码）。

事实源是代码侧 settings registry（crates/luna-config）。本脚本由 CI 调用，漂移即红。
页数、每页几项、去处（页 / 使用现场 / 内部）由 `luna-config` 的单测管，不在这里重复。

用法：
    python3 scripts/check-settings-registry.py <settings-registry.json> [<locales 目录>]
    python3 scripts/check-settings-registry.py --self-test

校验项：
  1) 每个设置有非空 i18n_key；onboarding.* 为 device 作用域；
  2) 每个设置在注册表之外都有代码读它（PRD-09-071「不设伪开关」）；
  3) 设置页里面板承载的键不得自造原生勾选框（ADR-122 ⑤）；
  4) 有序开关列表导出非空选项，名字键两种语言都在场；
  5) （给定 locales 目录时，下同）界面上出现的键有双语标签与选项标签；它所在的页、分节、
     使用现场都有双语名字——缺一个，界面上就是一个裸 key；
  6) 说明可以没有，有就必须中英成对，中文不超过一句话的长度（PRD-09-084）；
  7) 同义词中英成对，页的同义词不得指向不存在的页；
  8) 分段控件的选项标签在两种语言下都排得下。
"""

import json
import os
import re
import sys

def validate(settings: list[dict]) -> list[str]:
    errors: list[str] = []

    for s in settings:
        if not s["i18n_key"].strip():
            errors.append(f"设置 {s['key']} 缺 i18n_key")

    for s in settings:
        if s["key"].startswith("onboarding.") and s["scope"] != "device":
            errors.append(f"onboarding 设置 {s['key']} 应为 device 作用域，实为 {s['scope']}")

    return errors


def validate_toggle_options(settings: list[dict], locales_dir: str | None) -> list[str]:
    """有序开关列表必须导出非空 `toggle_options`，且每个名字键在两种语言里存在。

    这种控件**不用** `option.<key>.<id>` 标签——它复用各对象已有的那一个名字（活动栏的七格
    就叫活动栏上的名字，PRD-07-003 / PRD-07-066「每个目的地只有一个名字键」）。故选项标签
    那条对它天然空跑；本条补上另一半：`label_key` 是 `ns:key`，去对应命名空间文件里找，找不到
    就是设置页里一整行裸 key。
    """
    errors: list[str] = []
    namespace_cache: dict[tuple[str, str], set[str]] = {}

    def namespace_keys(locale: str, namespace: str) -> set[str] | None:
        if locales_dir is None:
            return None
        cache_key = (locale, namespace)
        if cache_key not in namespace_cache:
            path = os.path.join(locales_dir, locale, f"{namespace}.json")
            if not os.path.exists(path):
                namespace_cache[cache_key] = set()
            else:
                with open(path, encoding="utf-8") as fh:
                    namespace_cache[cache_key] = flatten_keys(json.load(fh))
        return namespace_cache[cache_key]

    for s in settings:
        if s.get("control") != "ordered_toggle_list":
            continue
        options = s.get("toggle_options") or []
        if not options:
            errors.append(
                f"设置 {s['key']} 是 ordered_toggle_list 却没有导出 toggle_options"
                "——名字键校验会对它整项空跑"
            )
            continue
        ids = [o.get("id") for o in options]
        if len(set(ids)) != len(ids):
            errors.append(f"设置 {s['key']} 的 toggle_options 里有重复 id：{ids}")
        for option in options:
            label_key = option.get("label_key") or ""
            if ":" not in label_key:
                errors.append(
                    f"设置 {s['key']} 的选项「{option.get('id')}」名字键必须是 ns:key：{label_key!r}"
                )
                continue
            namespace, key = label_key.split(":", 1)
            for locale in ("zh-CN", "en-US"):
                keys = namespace_keys(locale, namespace)
                if keys is None:
                    continue
                if key not in keys:
                    errors.append(
                        f"设置 {s['key']} 的选项「{option.get('id')}」名字键缺失："
                        f"{locale}/{namespace}.json 无 {key}"
                    )
    return errors


# 分段控件一行排得下的**显示宽度**上限（中日韩字符记 2，西文记 1）。
#
# 不能按"字符数"量：中文 16 字与英文 16 字在同一列里差一倍宽。26 这个数由真机反推——
# 裂开过的两组分别是 27（英文 Small/Medium/Large/**Extra large**）与 43（中文
# 「Lunarca（暖调 + 月光金）」），当前排得下的最大一组是 25，故 26 恰好卡在中间。
SEGMENTED_WIDTH_BUDGET = 26


def display_width(text: str) -> int:
    """粗略显示宽度：中日韩字符占两格，其余一格。"""
    return sum(2 if ord(ch) > 0x2E80 else 1 for ch in text)


def validate_segmented_labels(
    settings: list[dict], registry_source: str, locales: dict[str, dict]
) -> list[str]:
    """分段控件的选项标签在**每一种语言**下都要排得下（PRD-09-070 ⑤b）。

    `SelectStyle` 的判据是「≤ 4 个**短**标签」，"短"必须被量：选项名里带括注、或英文
    标签是 "Extra large" 这类短语时，控件会挤成两排——headless 全绿，只有真机截图看得见。
    **判据认标签总宽，不认选项个数**：四个短标签排得下，三个里有一个是短语就排不下。
    """
    segmented = set()
    for block in re.findall(r"SettingSpec \{(.*?)\n    \},", registry_source, re.DOTALL):
        key = re.search(r'key: "([^"]+)"', block)
        if key and "SelectStyle::Segmented" in block:
            segmented.add(key.group(1))
    if not segmented:
        return ["注册表里一个分段控件都没有——本条判据恒真，等于这道门禁不存在"]
    errors: list[str] = []
    for setting in settings:
        if setting["key"] not in segmented:
            continue
        head, _, leaf = setting["key"].partition(".")
        for locale, bundle in locales.items():
            table = bundle.get("option", {}).get(head, {}).get(leaf, {})
            labels = [table.get(value, value) for value in setting.get("options", [])]
            width = sum(display_width(label) for label in labels)
            if width > SEGMENTED_WIDTH_BUDGET:
                errors.append(
                    f"{setting['key']} 是分段控件，但 {locale} 的选项标签合计宽 {width}"
                    f"（上限 {SEGMENTED_WIDTH_BUDGET}）：{labels}"
                    "——它会换行成两排，改短标签或在注册表里改用下拉"
                )
    return errors


# 一句说明最多这么长（中文字数，PRD-09-084）。写不下说明控件或命名没说清，先改那里。
DESC_BUDGET = 30


def validate_descriptions(settings: list[dict], locales: dict[str, dict]) -> list[str]:
    """说明可选；有就中英成对，中文不超过 `DESC_BUDGET` 字。"""
    errors: list[str] = []
    zh, en = flatten_entries(locales["zh-CN"]), flatten_entries(locales["en-US"])
    for setting in settings:
        key = setting["desc_i18n_key"].removeprefix("settings:")
        if (key in zh) != (key in en):
            errors.append(f"设置 {setting['key']} 的说明只有一种语言：{key}")
        text = zh.get(key)
        if isinstance(text, str) and len(text) > DESC_BUDGET:
            errors.append(f"设置 {setting['key']} 的说明 {len(text)} 字，上限 {DESC_BUDGET}：{text}")
        if setting["surface"] == "internal" and (key in zh or key in en):
            errors.append(f"设置 {setting['key']} 不在界面上，说明没人看得到：{key}")
    return errors


def validate_aliases(settings: list[dict], locales: dict[str, dict]) -> list[str]:
    """同义词中英成对：`<i18n_key>_aliases` 与 `group_aliases.<页>`。

    别名是**匹配面**而不是显示文案，漏译不会渲染成裸 key、不会有任何一处变红——
    表现只是"同一个词在中文界面搜得到、切成英文就搜不到"，没人会想到去查它。
    """

    def alias_keys(bundle: dict) -> set[str]:
        found = {f"group_aliases.{page}" for page in bundle.get("group_aliases", {})}
        for head, node in bundle.items():
            if not isinstance(node, dict):
                continue
            found |= {f"{head}.{leaf}" for leaf in node if leaf.endswith("_aliases")}
        return found

    zh, en = alias_keys(locales["zh-CN"]), alias_keys(locales["en-US"])
    known = {f"group_aliases.{s['page']}" for s in settings if s["page"]} | {
        f"{s['i18n_key'].removeprefix('settings:')}_aliases" for s in settings if s["surface"] != "internal"
    }
    dead = [f"同义词 {key} 对应的页或设置不在界面上" for key in sorted((zh | en) - known)]
    return dead + [
        f"同义词 {key} 只在 {have} 有，{miss} 缺——搜索会在一种语言下悄悄失灵"
        for key, have, miss in (
            *((k, "zh-CN", "en-US") for k in sorted(zh - en)),
            *((k, "en-US", "zh-CN") for k in sorted(en - zh)),
        )
    ]


def flatten_entries(tree: dict, prefix: str = "") -> dict[str, object]:
    """扁平化 locale JSON 为 `a.b.c` → 值。"""
    entries: dict[str, object] = {}
    for name, value in tree.items():
        path = f"{prefix}{name}"
        if isinstance(value, dict):
            entries |= flatten_entries(value, path + ".")
        else:
            entries[path] = value
    return entries


def flatten_keys(tree: dict, prefix: str = "") -> set[str]:
    """扁平化 locale JSON 为 `a.b.c` 键集合（`flatten_entries` 的投影，不另走一遍树）。"""
    return set(flatten_entries(tree, prefix))


def validate_i18n(
    settings: list[dict],
    locales: dict[str, dict],
    common_locales: dict[str, dict] | None = None,
) -> list[str]:
    """界面上出现的每个名字两种语言都在场：标签、选项、页、分节、使用现场。

    选项标签允许回落 `editor-core:lang.*`（语言码的标签只该有一份，在共享渲染包里）。
    """
    errors: list[str] = []
    flat = {locale: flatten_keys(tree) for locale, tree in locales.items()}
    common_flat = {
        locale: flatten_keys(tree) for locale, tree in (common_locales or {}).items()
    }
    for s in settings:
        if s["surface"] == "internal":
            continue
        if not s["i18n_key"].startswith("settings:"):
            errors.append(f"设置 {s['key']} 的 i18n_key 不在 settings 命名空间：{s['i18n_key']}")
            continue
        needed = [("标签", s["i18n_key"].removeprefix("settings:"))]
        if s["place"]:
            needed.append(("使用现场的名字", f"place.{s['place']}"))
        if s["page"]:
            needed += [
                ("页名", f"group.{s['page']}"),
                ("分节标题", f"section.{s['page']}.{s['section']}"),
            ]
        for locale, keys in flat.items():
            errors += [
                f"设置 {s['key']} 缺{what}：{locale}/settings.json 无 {key}"
                for what, key in needed
                if key not in keys
            ]
            for option in s.get("options", []):
                option_key = f"option.{s['key']}.{option}"
                if option_key not in keys and f"lang.{option}" not in common_flat.get(locale, set()):
                    errors.append(f"设置 {s['key']} 的选项「{option}」缺标签：{locale} 无 {option_key}")
    return errors


def run_self_test() -> int:
    failures: list[str] = []

    def check(name: str, errors: list[str], should_error: bool) -> None:
        if bool(errors) != should_error:
            failures.append(f"{name}: expected error={should_error}, got {errors}")

    row = {
        "key": "general.autostart",
        "page": "general",
        "section": "startup",
        "folded": False,
        "scope": "device",
        "i18n_key": "settings:general.autostart",
        "desc_i18n_key": "settings:general.autostart_desc",
        "control": "toggle",
        "options": [],
        "surface": "row",
        "place": None,
    }
    in_place = dict(row, page=None, section=None, surface="in_place", place="editor")
    internal = dict(row, page=None, section=None, surface="internal")
    names = {
        "general": {"autostart": "开机启动"},
        "group": {"general": "通用"},
        "section": {"general": {"startup": "启动"}},
        "place": {"editor": "编辑器"},
    }
    ok = {"zh-CN": names, "en-US": names}

    def without(*path: str) -> dict[str, dict]:
        """英文那份去掉一个键。"""
        tree = json.loads(json.dumps(names))
        node = tree
        for part in path[:-1]:
            node = node[part]
        del node[path[-1]]
        return {"zh-CN": names, "en-US": tree}

    check("valid", validate([row]), False)
    check("missing i18n", validate([dict(row, i18n_key="")]), True)
    check("onboarding scope", validate([dict(row, key="onboarding.completed", scope="vault")]), True)

    select = dict(row, options=["native", "zh"])
    select_names = dict(names, option={"general.autostart": {"native": "母语"}})
    select_ok = {"zh-CN": select_names, "en-US": select_names}
    common_ok = {"zh-CN": {"lang": {"zh": "中文"}}, "en-US": {"lang": {"zh": "Chinese"}}}
    for name, settings, locales, common, should_error in [
        ("row labelled", [row], ok, None, False),
        ("label missing in en", [row], without("general", "autostart"), None, True),
        ("page name missing", [row], without("group", "general"), None, True),
        ("section title missing", [row], without("section", "general", "startup"), None, True),
        ("in-place labelled", [in_place], ok, None, False),
        ("in-place needs no section", [in_place], without("section", "general", "startup"), None, False),
        ("place name missing", [in_place], without("place", "editor"), None, True),
        ("internal exempt", [internal], without("general", "autostart"), None, False),
        ("select options labelled", [select], select_ok, common_ok, False),
        ("select option label missing", [select], select_ok, None, True),
    ]:
        check(name, validate_i18n(settings, locales, common), should_error)

    def with_desc(zh: str | None, en: str | None) -> dict[str, dict]:
        return {
            locale: {"general": {} if text is None else {"autostart_desc": text}}
            for locale, text in (("zh-CN", zh), ("en-US", en))
        }

    for name, spec, locales, should_error in [
        ("no description is fine", row, with_desc(None, None), False),
        ("short description", row, with_desc("登录后自动打开。", "Opens at login."), False),
        ("description in one language", row, with_desc("登录后自动打开。", None), True),
        ("description too long", row, with_desc("开" * (DESC_BUDGET + 1), "Opens at login."), True),
        ("description nobody sees", internal, with_desc("登录后自动打开。", "Opens at login."), True),
    ]:
        check(name, validate_descriptions([spec], locales), should_error)

    # 分段控件的标签预算：中文排得下、英文裂开是常态，故两套口径各自校验。
    seg_src = 'SettingSpec {\n        key: "appearance.theme_family",\n        style: SelectStyle::Segmented,\n    },'
    seg_setting = {"key": "appearance.theme_family", "options": ["luna", "nebula"]}
    short = {loc: {"option": {"appearance": {"theme_family": {"luna": "Lunarca", "nebula": "Nebula"}}}}
             for loc in ("zh-CN", "en-US")}
    longish = {
        "zh-CN": {"option": {"appearance": {"theme_family": {"luna": "Lunarca（暖调 + 月光金）", "nebula": "星云（中性灰 + 紫）"}}}},
        "en-US": short["en-US"],
    }
    wide_en = {
        "zh-CN": short["zh-CN"],
        "en-US": {"option": {"appearance": {"theme_family": {"luna": "Small Medium Large", "nebula": "Extra large"}}}},
    }
    for name, bundles, should_error in [
        ("segmented labels fit", short, False),
        ("segmented labels overflow in zh", longish, True),
        ("segmented labels overflow in en only", wide_en, True),
    ]:
        errors = validate_segmented_labels([seg_setting], seg_src, bundles)
        if bool(errors) != should_error:
            failures.append(f"{name}: expected error={should_error}, got {errors}")
    # 判据自身不空跑：注册表里没有分段控件时必须报错。
    if not validate_segmented_labels([seg_setting], "", short):
        failures.append("segmented guard runs empty when no segmented control exists")

    # 同义词中英成对：只译一半时搜索会在一种语言下悄悄失灵；指向已不存在的页则永远匹配不到。
    aliases = {"group_aliases": {"general": "外观"}, "general": {"autostart_aliases": "自启"}}
    for name, en, should_error in [
        ("aliases paired", aliases, False),
        ("aliases half translated", dict(aliases, group_aliases={}), True),
        ("aliases of a page that is gone", dict(aliases, group_aliases={"general": "a", "ai_services": "b"}), True),
    ]:
        check(name, validate_aliases([row], {"zh-CN": aliases, "en-US": en}), should_error)

    # 面板承载的键不得配一个自造的原生控件（ADR-122 ⑤）。判据要同时抓住两件事：
    # 承载了那个键、且自造了控件——只占其一都不该红。
    # `surface` 的形状逐字取自 `target/settings-registry.json`（字符串，不是 TS 侧那个联合类型
    # 的对象形式）——自测编一个形状出来，测的就是一件线上不存在的事。
    panel_row = {"key": "provider.remote_asr_enabled", "surface": "panel"}
    row_row = dict(panel_row, key="ai.compute_mode", surface="row")
    for name, rows, sources, should_error in [
        (
            "panel key with a hand-rolled checkbox",
            [panel_row],
            {"a.tsx": 'const K = "provider.remote_asr_enabled";\n<input type="checkbox" />'},
            True,
        ),
        (
            "panel key going through SettingControl",
            [panel_row],
            {"a.tsx": 'const K = "provider.remote_asr_enabled";\n<SettingControl spec={s} />'},
            False,
        ),
        (
            # 与设置项无关的勾选框照常放过——本仓多处用它做一次性选择。
            "a checkbox with no registry key in sight",
            [panel_row],
            {"a.tsx": '<input type="checkbox" checked={includeVault} />'},
            False,
        ),
        (
            # 行承载的键不归这条判据：它本来就由 SettingsView 渲染。
            "row key is not this rule's business",
            [panel_row, row_row],
            {"a.tsx": 'const K = "ai.compute_mode";\n<input type="checkbox" />'},
            False,
        ),
        (
            # 注释里提到那个控件是**解释**，不是违规：判据只读代码，不读注释。
            "a comment explaining the old defect is not a defect",
            [panel_row],
            {
                "a.tsx": (
                    '// 此前手写了 <input type="checkbox" />\n'
                    'const K = "provider.remote_asr_enabled";\n<SettingControl />'
                )
            },
            False,
        ),
        (
            # URL 里的 `//` 不得被当成行注释吃掉后半截——那半截里正好有 key。
            "a settings:// url is not a line comment",
            [panel_row],
            {
                # 同一行里先 URL 后 key：把 `//` 当行注释的实现会连 key 一起吃掉，
                # 于是这条违规静默放过——夹具正是要区分这两种实现。
                "a.tsx": (
                    'const R = "settings://x"; const K = "provider.remote_asr_enabled";\n'
                    '<input type="checkbox" />'
                )
            },
            True,
        ),
        (
            # 判据不许空转：一个面板承载键都认不出来时必须自己报红，而不是恒绿。
            "no panel keys at all means the rule went blind",
            [row_row],
            {"a.tsx": "<div />"},
            True,
        ),
    ]:
        errors = validate_panel_controls(rows, sources)
        if bool(errors) != should_error:
            failures.append(f"{name}: expected error={should_error}, got {errors}")

    # 有序开关列表的名字键必须是 ns:key、且在两种语言的命名空间里都存在。
    import tempfile

    with tempfile.TemporaryDirectory() as locales_dir:
        for locale in ("zh-CN", "en-US"):
            os.makedirs(os.path.join(locales_dir, locale))
            with open(
                os.path.join(locales_dir, locale, "workspace.json"), "w", encoding="utf-8"
            ) as fh:
                json.dump({"nav": {"notes": "笔记"}}, fh)
        toggle_ok = {
            "key": "workspace.rail_layout",
            "control": "ordered_toggle_list",
            "toggle_options": [{"id": "notes", "label_key": "workspace:nav.notes", "locked": True}],
        }
        toggle_cases = [
            ("toggle list fully exported", [toggle_ok], False),
            ("toggle list without options", [dict(toggle_ok, toggle_options=[])], True),
            (
                "toggle list label key without namespace",
                [dict(toggle_ok, toggle_options=[{"id": "notes", "label_key": "nav.notes"}])],
                True,
            ),
            (
                "toggle list label key missing in locale",
                [dict(toggle_ok, toggle_options=[{"id": "x", "label_key": "workspace:nav.nope"}])],
                True,
            ),
            (
                "toggle list duplicate ids",
                [
                    dict(
                        toggle_ok,
                        toggle_options=[
                            {"id": "notes", "label_key": "workspace:nav.notes"},
                            {"id": "notes", "label_key": "workspace:nav.notes"},
                        ],
                    )
                ],
                True,
            ),
            ("other controls are untouched", [row], False),
        ]
        for name, rows, should_error in toggle_cases:
            errors = validate_toggle_options(rows, locales_dir)
            if bool(errors) != should_error:
                failures.append(f"{name}: expected error={should_error}, got {errors}")

    reader_cases = [
        ("a quoted key counts as a reader", 'get_bool("a.b")', "", False),
        ("a deep link counts as a reader", 'goTo("settings://notes/a.b")', "", False),
        ("a constant naming the key counts", "get_bool(A_KEY)", 'pub const A_KEY: &str = "a.b";', False),
        ("a longer key is not a reader", 'get_bool("a.b.c")', "", True),
        ("nobody reads it", "", 'pub const A_KEY: &str = "a.b";', True),
    ]
    for name, source, registry_source, should_error in reader_cases:
        errors = validate_settings_have_readers([{"key": "a.b"}], {"x.rs": source}, registry_source)
        if bool(errors) != should_error:
            failures.append(f"{name}: expected error={should_error}, got {errors}")

    if failures:
        print("SELF-TEST FAIL:")
        for failure in failures:
            print(f"  - {failure}")
        return 1
    print("SELF-TEST PASS")
    return 0


def stale_snapshot_reason(registry_path: str) -> str | None:
    """快照是不是比它的来源还旧。

    生成与校验是**分开两行**（AGENTS.md §3）：
        cargo run -p luna-app --bin export-settings-registry > target/settings-registry.json
        python3 scripts/check-settings-registry.py target/settings-registry.json …
    漏掉第一行时第二行**照样通过**——它验的是上一次留下的快照，而那份快照可能已经与
    注册表差了好几批改动——「校验通过」验的是陈旧数据，而没有任何东西会因此变红。

    故这里自己比一次时间戳。不在脚本里直接跑 cargo——那会让一个纯文本校验脚本变成
    需要完整 Rust 工具链才能运行的东西。
    """
    if not os.path.exists(registry_path):
        return f"{registry_path} 不存在"
    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    snapshot_mtime = os.path.getmtime(registry_path)
    for name in ("registry.rs", "layout.rs"):
        if snapshot_mtime < os.path.getmtime(os.path.join(repo_root, "crates/luna-config/src", name)):
            return f"{os.path.basename(registry_path)} 比 {name} 旧"
    return None


def frontend_tsx_sources(repo_root: str) -> dict[str, str]:
    """`apps/desktop/src/features` 下的全部 `.tsx`（测试与故事除外）。"""
    base = os.path.join(repo_root, "apps/desktop/src/features")
    out: dict[str, str] = {}
    for dirpath, _dirs, files in os.walk(base):
        for name in files:
            if not name.endswith(".tsx") or ".test." in name:
                continue
            path = os.path.join(dirpath, name)
            with open(path, encoding="utf-8") as fh:
                out[os.path.relpath(path, repo_root)] = fh.read()
    return out


# 面板里自造的原生控件。`<select` 不入判据：本仓多处用它做**非设置**的即时选择
# （导出格式、筛选档），把它们一并判红只会逼出一堆豁免。勾选框不同——设置族的布尔
# 一律是 `role="switch"` 的开关，一个原生勾选框出现在承载注册表键的文件里，必然是
# 绕过了注册表声明的那条路。
NATIVE_CONTROL_MARKERS = ('type="checkbox"',)


def strip_ts_comments(source: str) -> str:
    """剥掉 TS/TSX 的注释，保留字符串字面量。

    判据必须读**代码**而不是全文：注释里解释某个控件时会写出 `type="checkbox"`，
    读全文的守护会被注释喂饱而误报。

    走一遍字符状态机而不是正则：`settings://provider_model/...` 这种 URL 里有 `//`，
    正则版会把那一行的后半截当注释吃掉，而那半截里正好有 key。
    """
    out: list[str] = []
    i, n = 0, len(source)
    quote: str | None = None
    while i < n:
        ch = source[i]
        if quote is not None:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                out.append(source[i + 1])
                i += 2
                continue
            if ch == quote:
                quote = None
            i += 1
            continue
        if ch in "\"'`":
            quote = ch
            out.append(ch)
            i += 1
            continue
        if source.startswith("//", i):
            while i < n and source[i] != "\n":
                i += 1
            continue
        if source.startswith("/*", i):
            end = source.find("*/", i + 2)
            i = n if end == -1 else end + 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


RUST_TEST_MOD_RE = re.compile(
    r"\n#\[cfg\(test\)\]\n(?:#\[[^\n]*\]\n)*(?:pub(?:\([a-z]+\))? )?mod \w+ \{\n.*?\n\}\n", re.S
)
RUST_KEY_CONST_RE = re.compile(r'\bconst (\w+): &str = "([\w.]+)";')


def setting_reader_sources(repo_root: str) -> dict[str, str]:
    """注册表之外、可能读取设置的源码（去掉注释、测试与生成物）。"""
    out: dict[str, str] = {}
    for base in ("apps/desktop/src", "crates", "src-tauri/src"):
        for dirpath, dirs, files in os.walk(os.path.join(repo_root, base)):
            dirs[:] = [d for d in dirs if d not in ("target", "node_modules", "tests")]
            for name in files:
                rel = os.path.relpath(os.path.join(dirpath, name), repo_root)
                if (
                    not name.endswith((".rs", ".ts", ".tsx"))
                    or ".test." in name
                    or name.endswith("bindings.ts")
                    or rel == "crates/luna-config/src/registry.rs"
                ):
                    continue
                with open(os.path.join(repo_root, rel), encoding="utf-8") as fh:
                    text = fh.read()
                if name.endswith(".rs"):
                    text = RUST_TEST_MOD_RE.sub("\n", text)
                out[rel] = "\n".join(
                    line for line in text.split("\n") if not re.match(r"\s*(//|\*|/\*)", line)
                )
    return out


def validate_settings_have_readers(
    settings: list[dict], sources: dict[str, str], registry_source: str
) -> list[str]:
    """每个设置在注册表之外都要有人读它（PRD-09-071「不设伪开关」）。

    没人读的设置照样能改、能存、能搜到，只是不起任何作用，而类型检查与单测都不会红。
    判据是键的字面量（或注册表里那个键的常量名）出现在非测试代码里。
    """
    haystack = "\n".join(sources.values())
    const_of = {key: name for name, key in RUST_KEY_CONST_RE.findall(registry_source)}
    errors: list[str] = []
    for spec in settings:
        key = spec["key"]
        if re.search(rf'["\'`/]{re.escape(key)}["\'`]', haystack):
            continue
        name = const_of.get(key)
        if name and re.search(rf"\b{name}\b", haystack):
            continue
        errors.append(f"{key} 在注册表之外没有任何代码读取——改了不起作用，删掉它或接上功能")
    return errors


def validate_panel_controls(settings: list[dict], sources: dict[str, str]) -> list[str]:
    """面板承载的键必须走共享控件渲染器（ADR-122 ⑤）。

    判据：一个文件里**同时**出现 (a) 某个面板承载键的字面量、(b) 自造的原生控件 —— 即红。
    键清单取自注册表导出，不在这里维护第二份（维护第二份必然与注册表分叉，而分叉时
    没有任何东西会变红——这正是转写同意那一处的成因：注册表声明 `Toggle`，承载它的
    算力卡手写了原生勾选框，全应用唯一一个原生勾选框正好落在那条隐私同意上）。
    """
    # `surface` 在导出物里是**字符串**，不是 TS 侧的联合类型；形状认错时清单恒空、门禁恒绿，
    # 故下面那条「不许空转」。
    panel_keys = [s["key"] for s in settings if s["surface"] == "panel"]
    errors: list[str] = []
    if not panel_keys:
        return ["注册表里一个面板承载键都没有——判据已空转（多半是 `surface` 的形状变了）"]
    for path, raw in sorted(sources.items()):
        source = strip_ts_comments(raw)
        hit = next((marker for marker in NATIVE_CONTROL_MARKERS if marker in source), None)
        if hit is None:
            continue
        for key in panel_keys:
            if f'"{key}"' in source:
                errors.append(
                    f"{path} 承载注册表键 {key}，却自造了 {hit}；"
                    "面板承载的键必须走 SettingControl（ADR-122 ⑤）"
                )
    return errors


def main() -> int:
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        return run_self_test()

    if len(sys.argv) not in (2, 3):
        print(__doc__)
        return 2

    registry_path = sys.argv[1]
    locales_arg = sys.argv[2] if len(sys.argv) == 3 else None
    if stale := stale_snapshot_reason(registry_path):
        print(f"注册表快照已过期：{stale}")
        print("  重新生成：cargo run -p luna-app --bin export-settings-registry "
              "> target/settings-registry.json")
        return 1
    with open(registry_path, encoding="utf-8") as fh:
        settings = json.load(fh)
    errors = validate(settings)

    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    errors += validate_panel_controls(settings, frontend_tsx_sources(repo_root))
    with open(os.path.join(repo_root, "crates/luna-config/src/registry.rs"), encoding="utf-8") as fh:
        registry_source = fh.read()
    errors += validate_settings_have_readers(
        settings, setting_reader_sources(repo_root), registry_source
    )
    errors += validate_toggle_options(settings, locales_arg)

    if locales_arg is not None:
        locales_dir = locales_arg
        locales: dict[str, dict] = {}
        common_locales: dict[str, dict] = {}
        for locale in ("zh-CN", "en-US"):
            path = os.path.join(locales_dir, locale, "settings.json")
            with open(path, encoding="utf-8") as fh:
                locales[locale] = json.load(fh)
            # 语言码的标签在共享渲染包里（桌面与网页版共用一份）。
            common_path = os.path.join(
                repo_root, "packages/editor-core/src/locales", locale, "editor-core.json"
            )
            with open(common_path, encoding="utf-8") as fh:
                common_locales[locale] = json.load(fh)
        errors += validate_i18n(settings, locales, common_locales)
        errors += validate_descriptions(settings, locales)
        errors += validate_aliases(settings, locales)
        errors += validate_segmented_labels(settings, registry_source, locales)
    if errors:
        print("设置注册表一致性校验失败：")
        for err in errors:
            print(f"  - {err}")
        return 1

    shown = sum(s["surface"] != "internal" for s in settings)
    print(f"设置一致性校验通过（{len(settings)} 项，界面上 {shown} 项）。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
