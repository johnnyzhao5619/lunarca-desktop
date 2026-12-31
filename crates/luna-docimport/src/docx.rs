//! Word（.docx）→ HTML → Markdown（ADR-164 ⑥）。
//!
//! docx 是 zip 包里的一组 XML。这里只读正文（`word/document.xml`）以及解释它需要的样式、编号、
//! 关系与图片，走一遍生成简单的 HTML（标题、段落、列表、粗斜体、链接、表格、图片），再交给
//! 粘贴网页同一套 HTML → Markdown（与 MarkItDown 先转 HTML 的路子相同）。批注、修订、文本框、
//! 脚注不带入，记成 [`DocWarning`]。

use std::collections::HashMap;

use quick_xml::events::BytesStart;

use crate::ooxml::{
    attr, escape_attr, escape_text, for_each_node, image_tag, local, render, to_markdown, Block,
    ImageSink, Node, Package, Para, Rel, BULLETED, ORDERED,
};
use crate::{push_warning, Converted, DocImportError, DocWarning};

pub(crate) fn convert(
    bytes: &[u8],
    image_link: &mut dyn FnMut(usize, &str) -> String,
) -> Result<Converted, DocImportError> {
    let mut package = Package::open(bytes)?;
    let document = package
        .text("word/document.xml")?
        .ok_or_else(|| DocImportError::Corrupt("word/document.xml".into()))?;
    let rels = package.rels("word/document.xml")?;
    let styles = package
        .text("word/styles.xml")?
        .map(|xml| parse_styles(&xml))
        .unwrap_or_default();
    let numbering = package
        .text("word/numbering.xml")?
        .map(|xml| parse_numbering(&xml))
        .unwrap_or_default();
    let title = package
        .text("docProps/core.xml")?
        .and_then(|xml| parse_title(&xml));

    let mut walker = Walker::new(&rels, &styles);
    walker.run(&document)?;
    let html = render(
        &walker.blocks,
        |style| heading_level(&styles, style),
        |list, level| list == ORDERED || numbering.ordered(list, level),
    );
    let mut warnings = walker.warnings;
    let mut images = ImageSink::default();
    let html = images.place(
        &mut package,
        html,
        &walker.image_rels,
        &rels,
        "word",
        image_link,
        &mut warnings,
    )?;
    Ok(Converted {
        title,
        markdown: to_markdown(&html, &mut warnings),
        warnings,
        images: images.images,
    })
}

/// `w:b` / `w:i` 这类开关：没有 `w:val` 或值不是 0 / false / off 即为开。
fn toggle_on(e: &BytesStart<'_>) -> bool {
    !matches!(
        attr(e, b"val").as_deref(),
        Some("0" | "false" | "off" | "none")
    )
}

// ---- 关系、样式、编号、标题 ----

#[derive(Default)]
struct Style {
    name: Option<String>,
    based_on: Option<String>,
    outline: Option<u8>,
    /// 样式自带的编号与级别（Word 自带的「列表」样式就写在这里）。
    num_id: Option<String>,
    level: u8,
}

fn parse_styles(xml: &str) -> HashMap<String, Style> {
    let mut styles = HashMap::new();
    let mut current: Option<(String, Style)> = None;
    let _ = for_each_node(xml, |node| match node {
        Node::Open(e, _) => match e.name().as_ref() {
            b"w:style" => {
                current = (attr(&e, b"type").as_deref() == Some("paragraph"))
                    .then(|| attr(&e, b"styleId"))
                    .flatten()
                    .map(|id| (id, Style::default()));
            }
            b"w:name" => {
                if let Some((_, style)) = &mut current {
                    style.name = attr(&e, b"val");
                }
            }
            b"w:basedOn" => {
                if let Some((_, style)) = &mut current {
                    style.based_on = attr(&e, b"val");
                }
            }
            b"w:outlineLvl" => {
                if let Some((_, style)) = &mut current {
                    style.outline = attr(&e, b"val").and_then(|v| v.parse().ok());
                }
            }
            b"w:numId" => {
                if let Some((_, style)) = &mut current {
                    style.num_id = attr(&e, b"val");
                }
            }
            b"w:ilvl" => {
                if let Some((_, style)) = &mut current {
                    style.level = attr(&e, b"val").and_then(|v| v.parse().ok()).unwrap_or(0);
                }
            }
            _ => {}
        },
        Node::Close(name, _) if name == b"w:style" => {
            if let Some((id, style)) = current.take() {
                styles.insert(id, style);
            }
        }
        _ => {}
    });
    styles
}

/// 样式对应的标题级别（1–6）；`None` = 正文。中英文样式名与大纲级别都认，沿 `basedOn` 往上找。
fn heading_level(styles: &HashMap<String, Style>, style_id: &str) -> Option<u8> {
    let mut id = style_id.to_owned();
    for _ in 0..8 {
        let Some(style) = styles.get(&id) else {
            return level_from_name(&id);
        };
        if let Some(level) = style.name.as_deref().and_then(level_from_name) {
            return Some(level);
        }
        if let Some(outline) = style.outline.filter(|o| *o < 9) {
            return Some((outline + 1).min(6));
        }
        id = style.based_on.clone()?;
    }
    None
}

/// 段落的编号与级别：段落上没写就看它的样式，沿 `basedOn` 往上找；编号 0 = 明确不编号。
fn para_list(styles: &HashMap<String, Style>, para: &Para) -> Option<(String, u8)> {
    let chain = || {
        let parent = |id: &Option<String>| id.as_ref().and_then(|id| styles.get(id));
        std::iter::successors(parent(&para.style), move |style| parent(&style.based_on)).take(8)
    };
    let (num_id, level) = para
        .num_id
        .clone()
        .map(|id| (id, para.level))
        .or_else(|| chain().find_map(|style| Some((style.num_id.clone()?, style.level))))
        .filter(|(id, _)| id != "0")?;
    chain()
        .find_map(list_by_name)
        .filter(|_| level == 0)
        .or(Some((num_id, level)))
}

/// 「List Bullet 2」「List Number 3」这类自带样式各用一套单级编号，第几级只写在名字里
/// （Word 各语言版存的都是英文名）。
fn list_by_name(style: &Style) -> Option<(String, u8)> {
    let name = style.name.as_deref()?.to_lowercase();
    let (kind, level) = match name.strip_prefix("list number ") {
        Some(level) => (ORDERED, level),
        None => (BULLETED, name.strip_prefix("list bullet ")?),
    };
    let level: u8 = level.parse().ok().filter(|n| (2..=5).contains(n))?;
    Some((kind.to_owned(), level - 1))
}

fn level_from_name(name: &str) -> Option<u8> {
    let lower = name.trim().to_lowercase();
    if lower == "title" || lower == "标题" {
        return Some(1);
    }
    let digits = lower
        .strip_prefix("heading")
        .or_else(|| lower.strip_prefix("标题"))?
        .trim();
    digits
        .parse::<u8>()
        .ok()
        .filter(|n| *n >= 1)
        .map(|n| n.min(6))
}

/// 编号：`numId` → 各级是否为有序（不是项目符号）。
#[derive(Default)]
struct Numbering {
    abstract_formats: HashMap<String, HashMap<u8, String>>,
    num_to_abstract: HashMap<String, String>,
}

impl Numbering {
    fn ordered(&self, num_id: &str, level: u8) -> bool {
        self.num_to_abstract
            .get(num_id)
            .and_then(|abs| self.abstract_formats.get(abs))
            .and_then(|levels| levels.get(&level))
            .is_some_and(|fmt| fmt != "bullet" && fmt != "none")
    }
}

fn parse_numbering(xml: &str) -> Numbering {
    let mut numbering = Numbering::default();
    let mut abstract_id: Option<String> = None;
    let mut level: Option<u8> = None;
    let mut num_id: Option<String> = None;
    let _ = for_each_node(xml, |node| match node {
        Node::Open(e, _) => match e.name().as_ref() {
            b"w:abstractNum" => abstract_id = attr(&e, b"abstractNumId"),
            b"w:lvl" => level = attr(&e, b"ilvl").and_then(|v| v.parse().ok()),
            b"w:numFmt" => {
                if let (Some(abs), Some(lvl), Some(fmt)) = (&abstract_id, level, attr(&e, b"val")) {
                    numbering
                        .abstract_formats
                        .entry(abs.clone())
                        .or_default()
                        .insert(lvl, fmt);
                }
            }
            b"w:num" => num_id = attr(&e, b"numId"),
            b"w:abstractNumId" => {
                if let (Some(num), Some(abs)) = (&num_id, attr(&e, b"val")) {
                    numbering.num_to_abstract.insert(num.clone(), abs);
                }
            }
            _ => {}
        },
        Node::Close(name, _) => match name.as_slice() {
            b"w:abstractNum" => abstract_id = None,
            b"w:lvl" => level = None,
            b"w:num" => num_id = None,
            _ => {}
        },
        Node::Text(_) => {}
    });
    numbering
}

fn parse_title(xml: &str) -> Option<String> {
    let mut in_title = false;
    let mut title = String::new();
    let _ = for_each_node(xml, |node| match node {
        Node::Open(e, empty) => in_title = !empty && e.name().as_ref() == b"dc:title",
        Node::Close(..) => in_title = false,
        Node::Text(text) if in_title => title.push_str(&text),
        Node::Text(_) => {}
    });
    let title = title.trim().to_owned();
    (!title.is_empty()).then_some(title)
}

// ---- 正文 ----

#[derive(Default)]
struct Run {
    bold: bool,
    italic: bool,
    html: String,
}

struct Walker<'r> {
    rels: &'r HashMap<String, Rel>,
    styles: &'r HashMap<String, Style>,
    blocks: Vec<Block>,
    warnings: Vec<DocWarning>,
    /// 出现过的图片关系 id（序号即占位号）。
    image_rels: Vec<String>,
    depth: usize,
    /// 正在跳过的子树起点深度。
    skip_from: Option<usize>,
    para: Option<Para>,
    run: Option<Run>,
    in_ppr: bool,
    in_rpr: bool,
    in_text: bool,
    /// 每层超链接是否输出了 `<a>`（关闭时对应输出 `</a>`）。
    links: Vec<bool>,
    /// 图片：起点深度与找到的关系 id、替代文字。
    drawing: Option<(usize, Option<String>, Option<String>)>,
    table_depth: usize,
    rows: Vec<Vec<String>>,
    cell: Option<String>,
    cell_span: usize,
}

impl<'r> Walker<'r> {
    fn new(rels: &'r HashMap<String, Rel>, styles: &'r HashMap<String, Style>) -> Self {
        Self {
            rels,
            styles,
            blocks: Vec::new(),
            warnings: Vec::new(),
            image_rels: Vec::new(),
            depth: 0,
            skip_from: None,
            para: None,
            run: None,
            in_ppr: false,
            in_rpr: false,
            in_text: false,
            links: Vec::new(),
            drawing: None,
            table_depth: 0,
            rows: Vec::new(),
            cell: None,
            cell_span: 1,
        }
    }

    fn run(&mut self, xml: &str) -> Result<(), DocImportError> {
        for_each_node(xml, |node| match node {
            Node::Open(e, empty) => {
                if !empty {
                    self.depth += 1;
                }
                if self.skip_from.is_none() {
                    self.open(&e, empty);
                }
            }
            Node::Close(name, empty) => {
                if self.skip_from.is_none() {
                    self.close(&name, empty);
                }
                if !empty {
                    if self.skip_from == Some(self.depth) {
                        self.skip_from = None;
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
            }
            Node::Text(text) => {
                if self.skip_from.is_none() && self.in_text && self.drawing.is_none() {
                    if let Some(run) = &mut self.run {
                        run.html.push_str(&escape_text(&text));
                    }
                }
            }
        })
    }

    fn skip(&mut self, empty: bool) {
        if !empty {
            self.skip_from = Some(self.depth);
        }
    }

    fn open(&mut self, e: &BytesStart<'_>, empty: bool) {
        let name = e.name();
        let name = name.as_ref();
        if self.drawing.is_some() {
            match local(name) {
                b"blip" | b"imagedata" => {
                    let id = attr(e, b"embed").or_else(|| attr(e, b"id"));
                    if let (Some((_, rel, _)), Some(id)) = (&mut self.drawing, id) {
                        rel.get_or_insert(id);
                    }
                }
                b"docPr" => {
                    let alt = attr(e, b"descr").filter(|s| !s.trim().is_empty());
                    if let (Some((_, _, slot)), Some(alt)) = (&mut self.drawing, alt) {
                        *slot = Some(alt);
                    }
                }
                b"txbxContent" => {
                    push_warning(&mut self.warnings, DocWarning::TextBoxesDropped);
                    self.skip(empty);
                }
                _ => {}
            }
            return;
        }
        match name {
            b"w:p" => self.para = Some(Para::default()),
            b"w:pPr" => self.in_ppr = !empty,
            b"w:rPr" => self.in_rpr = !empty,
            b"w:pStyle" if self.in_ppr => {
                if let Some(para) = &mut self.para {
                    para.style = attr(e, b"val");
                }
            }
            b"w:ilvl" if self.in_ppr => {
                if let Some(para) = &mut self.para {
                    para.level = attr(e, b"val").and_then(|v| v.parse().ok()).unwrap_or(0);
                }
            }
            b"w:numId" if self.in_ppr => {
                if let Some(para) = &mut self.para {
                    para.num_id = attr(e, b"val");
                }
            }
            b"w:sectPr" => self.skip(empty),
            b"w:tabs" if self.in_ppr => self.skip(empty),
            b"w:r" => self.run = Some(Run::default()),
            b"w:b" if self.in_rpr && !self.in_ppr => {
                if let Some(run) = &mut self.run {
                    run.bold = toggle_on(e);
                }
            }
            b"w:i" if self.in_rpr && !self.in_ppr => {
                if let Some(run) = &mut self.run {
                    run.italic = toggle_on(e);
                }
            }
            b"w:t" => self.in_text = !empty,
            b"w:tab" if !self.in_ppr => self.push_run_html(" "),
            b"w:br" => {
                if attr(e, b"type").as_deref() != Some("page") {
                    self.push_run_html("<br>");
                }
            }
            b"w:cr" => self.push_run_html("<br>"),
            b"w:noBreakHyphen" => self.push_run_html("-"),
            b"w:del" | b"w:moveFrom" => {
                push_warning(&mut self.warnings, DocWarning::TrackedChangesDropped);
                self.skip(empty);
            }
            b"w:ins" | b"w:moveTo" => {
                push_warning(&mut self.warnings, DocWarning::TrackedChangesDropped);
            }
            b"w:instrText" | b"w:delInstrText" => self.skip(empty),
            b"w:footnoteReference" | b"w:endnoteReference" => {
                push_warning(&mut self.warnings, DocWarning::NotesDropped);
            }
            b"w:commentReference" | b"w:commentRangeStart" => {
                push_warning(&mut self.warnings, DocWarning::CommentsDropped);
            }
            b"w:txbxContent" => {
                push_warning(&mut self.warnings, DocWarning::TextBoxesDropped);
                self.skip(empty);
            }
            b"mc:Fallback" => self.skip(empty),
            b"w:drawing" | b"w:pict" | b"w:object" if !empty => {
                self.drawing = Some((self.depth, None, None));
            }
            b"w:hyperlink" => {
                let href = attr(e, b"id")
                    .and_then(|id| self.rels.get(&id))
                    .filter(|rel| rel.external)
                    .map(|rel| rel.target.clone());
                let opened = match (&mut self.para, href) {
                    (Some(para), Some(href)) if !empty => {
                        para.push_raw(format!("<a href=\"{}\">", escape_attr(&href)));
                        true
                    }
                    _ => false,
                };
                if !empty {
                    self.links.push(opened);
                }
            }
            b"w:tbl" => {
                self.table_depth += 1;
                if self.table_depth == 1 {
                    self.rows.clear();
                } else {
                    push_warning(&mut self.warnings, DocWarning::TableFlattened);
                }
            }
            b"w:tr" if self.table_depth == 1 => self.rows.push(Vec::new()),
            b"w:tc" if self.table_depth == 1 => {
                self.cell = Some(String::new());
                self.cell_span = 1;
            }
            b"w:gridSpan" if self.table_depth == 1 => {
                self.cell_span = attr(e, b"val")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1)
                    .max(1);
                if self.cell_span > 1 {
                    push_warning(&mut self.warnings, DocWarning::TableFlattened);
                }
            }
            b"w:vMerge" if self.table_depth == 1 => {
                push_warning(&mut self.warnings, DocWarning::TableFlattened);
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &[u8], empty: bool) {
        if let Some((start, rel, alt)) = &self.drawing {
            if empty || *start != self.depth {
                return;
            }
            let (rel, alt) = (rel.clone(), alt.clone());
            self.drawing = None;
            let alt = escape_attr(alt.as_deref().unwrap_or_default());
            let html = match rel {
                Some(rel) => {
                    let index = match self.image_rels.iter().position(|r| *r == rel) {
                        Some(index) => index,
                        None => {
                            self.image_rels.push(rel);
                            self.image_rels.len() - 1
                        }
                    };
                    image_tag(index, &alt)
                }
                None => alt,
            };
            self.push_run_html(&html);
            return;
        }
        match name {
            b"w:pPr" => self.in_ppr = false,
            b"w:rPr" => self.in_rpr = false,
            b"w:t" => self.in_text = false,
            b"w:r" => {
                if let (Some(run), Some(para)) = (self.run.take(), &mut self.para) {
                    para.push_run(run.bold, run.italic, run.html);
                }
            }
            b"w:hyperlink" => {
                if self.links.pop() == Some(true) {
                    if let Some(para) = &mut self.para {
                        para.push_raw("</a>".into());
                    }
                }
            }
            b"w:p" => self.finish_para(),
            b"w:tc" if self.table_depth == 1 => {
                if let (Some(cell), Some(row)) = (self.cell.take(), self.rows.last_mut()) {
                    row.push(cell);
                    row.extend(std::iter::repeat_n(String::new(), self.cell_span - 1));
                }
            }
            b"w:tbl" => {
                if self.table_depth == 1 {
                    let rows = std::mem::take(&mut self.rows);
                    if rows.iter().any(|row| !row.is_empty()) {
                        self.blocks.push(Block::Table(rows));
                    }
                }
                self.table_depth = self.table_depth.saturating_sub(1);
            }
            _ => {}
        }
    }

    fn push_run_html(&mut self, html: &str) {
        if let Some(run) = &mut self.run {
            run.html.push_str(html);
        } else if let Some(para) = &mut self.para {
            para.push_run(false, false, html.to_owned());
        }
    }

    fn finish_para(&mut self) {
        let Some(para) = self.para.take() else {
            return;
        };
        let html = para.inline_html();
        if self.table_depth > 0 {
            if let Some(cell) = &mut self.cell {
                if !html.is_empty() {
                    if !cell.is_empty() {
                        cell.push_str("<br>");
                    }
                    cell.push_str(&html);
                }
            }
            return;
        }
        if html.is_empty() {
            return;
        }
        self.blocks.push(Block::Para {
            list: para_list(self.styles, &para),
            style: para.style,
            html,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
                      xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
                      xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
                      xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
                      xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"";

    fn docx(body: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let document =
            format!("<?xml version=\"1.0\"?><w:document {NS}><w:body>{body}</w:body></w:document>");
        let mut parts = vec![("word/document.xml", document.as_bytes())];
        parts.extend_from_slice(extra);
        crate::ooxml::zip_of(&parts)
    }

    const STYLES: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
        <w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/></w:style>
        <w:style w:type="paragraph" w:styleId="Subtitle2"><w:name w:val="My Sub"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="Derived"><w:name w:val="Derived"/><w:basedOn w:val="1"/></w:style>
        <w:style w:type="paragraph" w:styleId="ListBullet"><w:name w:val="List Bullet"/><w:pPr><w:numPr><w:numId w:val="2"/></w:numPr></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="ListNumber"><w:name w:val="List Number"/><w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="ListNumber2"><w:name w:val="List Number 2"/><w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="Steps"><w:name w:val="Steps 2"/><w:basedOn w:val="ListNumber"/></w:style>
        </w:styles>"#;

    const NUMBERING: &str = r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
        <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>
        <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>
        <w:abstractNum w:abstractNumId="2"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>
        <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
        <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
        <w:num w:numId="3"><w:abstractNumId w:val="2"/></w:num>
        </w:numbering>"#;

    fn para(style: Option<&str>, num: Option<(u8, u8)>, runs: &str) -> String {
        let mut ppr = String::new();
        if let Some(style) = style {
            ppr.push_str(&format!("<w:pStyle w:val=\"{style}\"/>"));
        }
        if let Some((id, lvl)) = num {
            ppr.push_str(&format!(
                "<w:numPr><w:ilvl w:val=\"{lvl}\"/><w:numId w:val=\"{id}\"/></w:numPr>"
            ));
        }
        format!("<w:p><w:pPr>{ppr}<w:rPr><w:b/></w:rPr></w:pPr>{runs}</w:p>")
    }

    fn run(text: &str, bold: bool, italic: bool) -> String {
        let mut rpr = String::new();
        if bold {
            rpr.push_str("<w:b/>");
        }
        if italic {
            rpr.push_str("<w:i w:val=\"1\"/>");
        }
        format!("<w:r><w:rPr>{rpr}</w:rPr><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
    }

    fn convert_body(body: &str) -> Converted {
        let bytes = docx(
            body,
            &[
                ("word/styles.xml", STYLES.as_bytes()),
                ("word/numbering.xml", NUMBERING.as_bytes()),
            ],
        );
        convert(&bytes, &mut |i, ext| format!("assets/img-{i}.{ext}")).unwrap()
    }

    #[test]
    fn headings_by_style_name_outline_and_based_on() {
        let body = [
            para(Some("1"), None, &run("第一章", false, false)),
            para(Some("Subtitle2"), None, &run("小节", false, false)),
            para(Some("Derived"), None, &run("派生", false, false)),
            para(Some("Heading3"), None, &run("没有样式表也认", false, false)),
            para(
                None,
                None,
                &run("正文 &amp; 符号 &lt;tag&gt;", false, false),
            ),
        ]
        .concat();
        let md = convert_body(&body).markdown;
        assert!(
            md.starts_with("# 第一章\n\n## 小节\n\n# 派生\n\n### 没有样式表也认\n\n正文 & 符号 "),
            "实际：{md}"
        );
        assert!(md.contains("tag"), "实际：{md}");
    }

    #[test]
    fn runs_merge_and_emphasis_hugs_text() {
        let body = para(
            None,
            None,
            &[
                run("开头 ", false, false),
                run("加", true, false),
                run("粗 ", true, false),
                run("斜体", false, true),
                run("。", false, false),
            ]
            .concat(),
        );
        assert_eq!(convert_body(&body).markdown, "开头 **加粗** *斜体*。");
    }

    #[test]
    fn lists_nest_by_level_and_pick_ordered_or_bullet() {
        let body = [
            para(None, Some((1, 0)), &run("一", false, false)),
            para(None, Some((1, 1)), &run("子项", false, false)),
            para(None, Some((1, 0)), &run("二", false, false)),
            para(None, None, &run("隔开", false, false)),
            para(None, Some((2, 0)), &run("要点", false, false)),
        ]
        .concat();
        let md = convert_body(&body).markdown;
        // 编号按顺序写，子项缩进在上一项之下。
        assert_eq!(md, "1. 一\n\n    - 子项\n2. 二\n\n隔开\n\n- 要点");
    }

    /// 圆点列表后面紧跟编号列表（或反过来）：各是各的列表，不接在前一个后面跟着它的样子。
    #[test]
    fn a_list_of_the_other_kind_right_after_starts_its_own() {
        let body = [
            para(None, Some((2, 0)), &run("要点", false, false)),
            para(None, Some((1, 0)), &run("第一步", false, false)),
            para(None, Some((1, 0)), &run("第二步", false, false)),
            para(None, Some((2, 0)), &run("再一条", false, false)),
        ]
        .concat();
        assert_eq!(
            convert_body(&body).markdown,
            "- 要点\n\n1. 第一步\n2. 第二步\n\n- 再一条"
        );
    }

    /// Word 自带的「列表项目符号 / 列表编号」样式：编号写在样式里，段落上没有；第几级只写在样式名里。
    #[test]
    fn lists_made_with_list_styles_are_lists_too() {
        let body = [
            para(Some("ListBullet"), None, &run("要点", false, false)),
            para(Some("ListNumber"), None, &run("第一步", false, false)),
            para(Some("ListNumber2"), None, &run("分两次", false, false)),
            // 同一样式另起编号，或由 LibreOffice 存过：段落上直接写了编号，级别仍是 0。
            para(
                Some("ListNumber2"),
                Some((3, 0)),
                &run("再试一次", false, false),
            ),
            para(Some("Steps"), None, &run("第二步", false, false)),
            para(
                Some("ListNumber"),
                Some((0, 0)),
                &run("去掉了编号", false, false),
            ),
        ]
        .concat();
        assert_eq!(
            convert_body(&body).markdown,
            "- 要点\n\n1. 第一步\n\n    1. 分两次\n    2. 再试一次\n2. 第二步\n\n去掉了编号"
        );
    }

    #[test]
    fn tables_links_tracked_changes_and_notes() {
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId9" Type="hyperlink" Target="https://example.com/a?b=1&amp;c=2" TargetMode="External"/>
            </Relationships>"#;
        let body = format!(
            "<w:tbl><w:tr><w:tc>{h1}</w:tc><w:tc>{h2}</w:tc></w:tr>\
             <w:tr><w:tc><w:tcPr><w:gridSpan w:val=\"2\"/></w:tcPr>{c}</w:tc></w:tr></w:tbl>\
             <w:p><w:hyperlink r:id=\"rId9\">{link}</w:hyperlink>\
             <w:del><w:r><w:delText>删掉的</w:delText></w:r></w:del>\
             <w:ins><w:r><w:t>新加的</w:t></w:r></w:ins>\
             <w:r><w:footnoteReference w:id=\"1\"/></w:r>\
             <w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>PAGE</w:instrText></w:r>\
             <w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>",
            h1 = para(None, None, &run("名称", false, false)),
            h2 = para(None, None, &run("说明", false, false)),
            c = para(None, None, &run("合并 | 的", false, false)),
            link = run("链接", false, false),
        );
        let bytes = docx(&body, &[("word/_rels/document.xml.rels", rels.as_bytes())]);
        let converted = convert(&bytes, &mut |_, _| unreachable!()).unwrap();
        let md = &converted.markdown;
        assert!(md.contains("| 名称 | 说明 |"), "实际：{md}");
        assert!(md.contains("合并 \\| 的"), "实际：{md}");
        assert!(
            md.contains("[链接](https://example.com/a?b=1&c=2)"),
            "实际：{md}"
        );
        assert!(
            md.contains("新加的") && !md.contains("删掉的") && !md.contains("PAGE"),
            "实际：{md}"
        );
        assert_eq!(
            converted.warnings,
            vec![
                DocWarning::TableFlattened,
                DocWarning::TrackedChangesDropped,
                DocWarning::NotesDropped
            ]
        );
    }

    #[test]
    fn images_are_extracted_once_and_text_boxes_dropped() {
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId5" Type="image" Target="media/image1.png"/>
            <Relationship Id="rId6" Type="image" Target="media/image2.emf"/>
            </Relationships>"#;
        let drawing = |id: &str| {
            format!(
                "<w:r><w:drawing><wp:inline><wp:docPr id=\"1\" name=\"图\" descr=\"示意图\"/>\
                 <a:graphic><a:graphicData><a:blip r:embed=\"{id}\"/></a:graphicData></a:graphic>\
                 </wp:inline></w:drawing></w:r>"
            )
        };
        let body = format!(
            "<w:p>{}{}{}<w:r><mc:AlternateContent><mc:Choice><w:drawing><w:txbxContent><w:p><w:r><w:t>框里的字</w:t></w:r></w:p></w:txbxContent></w:drawing></mc:Choice>\
             <mc:Fallback><w:pict><w:txbxContent><w:p><w:r><w:t>框里的字</w:t></w:r></w:p></w:txbxContent></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>",
            drawing("rId5"),
            drawing("rId5"),
            drawing("rId6"),
        );
        let bytes = docx(
            &body,
            &[
                ("word/_rels/document.xml.rels", rels.as_bytes()),
                ("word/media/image1.png", b"PNG"),
                ("word/media/image2.emf", b"EMF"),
            ],
        );
        let mut calls = Vec::new();
        let converted = convert(&bytes, &mut |i, ext| {
            calls.push((i, ext.to_owned()));
            format!("assets/图 {i}.{ext}")
        })
        .unwrap();
        assert_eq!(calls, vec![(0, "png".to_owned())]);
        assert_eq!(converted.images.len(), 1);
        assert_eq!(converted.images[0].bytes, b"PNG");
        assert_eq!(
            converted.markdown.matches("![示意图](").count(),
            2,
            "实际：{}",
            converted.markdown
        );
        assert!(!converted.markdown.contains("框里的字"));
        assert!(converted.warnings.contains(&DocWarning::TextBoxesDropped));
        assert!(converted.warnings.contains(&DocWarning::ImagesOmitted));
    }

    #[test]
    fn title_from_core_properties_and_corrupt_input() {
        let core = r#"<cp:coreProperties xmlns:cp="x" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>访谈提纲</dc:title></cp:coreProperties>"#;
        let bytes = docx(
            &para(None, None, &run("正文", false, false)),
            &[("docProps/core.xml", core.as_bytes())],
        );
        assert_eq!(
            convert(&bytes, &mut |_, _| unreachable!())
                .unwrap()
                .title
                .as_deref(),
            Some("访谈提纲")
        );
        assert!(matches!(
            convert(b"not a zip", &mut |_, _| unreachable!()),
            Err(DocImportError::Corrupt(_))
        ));
    }

    #[test]
    fn an_entry_that_inflates_past_the_cap_is_refused() {
        // 上限多一个字节的样式表：压缩后只有几百 KB，解出来超了上限。
        let huge = vec![b' '; crate::MAX_DOCUMENT_BYTES as usize + 1];
        let bytes = docx(
            &para(None, None, &run("正文", false, false)),
            &[("word/styles.xml", &huge)],
        );
        assert!(bytes.len() < 1024 * 1024);
        assert!(matches!(
            convert(&bytes, &mut |_, _| unreachable!()),
            Err(DocImportError::TooLarge)
        ));
    }
}
