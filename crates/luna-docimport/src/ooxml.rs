//! Office 文档（.docx / .pptx）共用的读取：从 zip 包里取零件、走 XML、段落与列表 → HTML、图片落点
//! （ADR-164 ⑥ ⑪ ⑫）。

use std::collections::HashMap;
use std::io::{Cursor, Read};

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::{push_warning, DocImportError, DocWarning, EmbeddedImage};

/// 整包累计最多解出这么多：单个条目不超限、条目却有几百个的包同样会占满内存。
const MAX_UNPACKED_BYTES: u64 = 4 * crate::MAX_DOCUMENT_BYTES;

/// 图片在 HTML 里的占位（私用区字符，正文里不会出现）；走完正文再换成真正的链接。
const IMAGE_MARK: char = '\u{E000}';

/// 浏览器画不出来的图片格式（Windows 图元文件）：只留替代文字。
const UNRENDERABLE_IMAGES: [&str; 4] = ["emf", "wmf", "emz", "wmz"];

/// 加了打开密码的 Office 文件不是 zip，是 OLE 容器，正文加密在名为 `EncryptedPackage` 的流里
/// （目录项里的名字是 UTF-16LE）。
fn is_password_protected(bytes: &[u8]) -> bool {
    let name: Vec<u8> = "EncryptedPackage"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    bytes.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1")
        && bytes.windows(name.len()).any(|window| window == name)
}

/// 一个打开的 Office 文件（zip 包）。
pub(crate) struct Package<'a> {
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    /// 还能解出多少字节。
    remaining: u64,
}

impl<'a> Package<'a> {
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Self, DocImportError> {
        let zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| {
            if is_password_protected(bytes) {
                DocImportError::Encrypted
            } else {
                DocImportError::Corrupt(e.to_string())
            }
        })?;
        Ok(Self {
            zip,
            remaining: MAX_UNPACKED_BYTES,
        })
    }

    pub(crate) fn text(&mut self, name: &str) -> Result<Option<String>, DocImportError> {
        Ok(self
            .bytes(name)?
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn bytes(&mut self, name: &str) -> Result<Option<Vec<u8>>, DocImportError> {
        let file = match self.zip.by_name(name) {
            Ok(file) => file,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(DocImportError::Corrupt(e.to_string())),
        };
        // 压缩比没有上限（2 MB 的 docx 能解出 2 GB）：解压只读到上限多一个字节，超了就拒。
        let limit = self.remaining.min(crate::MAX_DOCUMENT_BYTES);
        let mut bytes = Vec::new();
        file.take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| DocImportError::Corrupt(e.to_string()))?;
        if bytes.len() as u64 > limit {
            return Err(DocImportError::TooLarge);
        }
        self.remaining -= bytes.len() as u64;
        Ok(Some(bytes))
    }

    /// 零件 `part` 的关系表；没有为空。
    pub(crate) fn rels(&mut self, part: &str) -> Result<HashMap<String, Rel>, DocImportError> {
        let (dir, name) = part.rsplit_once('/').unwrap_or(("", part));
        Ok(self
            .text(&format!("{dir}/_rels/{name}.rels"))?
            .map(|xml| parse_rels(&xml))
            .unwrap_or_default())
    }
}

/// 关系里的 `Target` 相对它所属零件的目录 `base`；以 `/` 开头的是包根路径。
pub(crate) fn resolve_part(base: &str, target: &str) -> String {
    if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_owned();
    }
    let mut parts: Vec<&str> = base.split('/').collect();
    for segment in target.split('/') {
        match segment {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// 第 `index` 个图片引用的占位；`alt` 已转义。
pub(crate) fn image_tag(index: usize, alt: &str) -> String {
    format!("<img src=\"{IMAGE_MARK}{index}{IMAGE_MARK}\" alt=\"{alt}\">")
}

/// 图片落点：同一张图不管在文档里引用几次，只落一份。
#[derive(Default)]
pub(crate) struct ImageSink {
    /// 包内路径 → 正文里的链接；`None` = 带不进来。
    links: HashMap<String, Option<String>>,
    pub(crate) images: Vec<EmbeddedImage>,
}

impl ImageSink {
    /// 把 `html` 里的占位换成真正的链接；`rel_ids` 按占位序号排好，路径相对 `base`。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn place(
        &mut self,
        package: &mut Package<'_>,
        mut html: String,
        rel_ids: &[String],
        rels: &HashMap<String, Rel>,
        base: &str,
        image_link: &mut dyn FnMut(usize, &str) -> String,
        warnings: &mut Vec<DocWarning>,
    ) -> Result<String, DocImportError> {
        for (index, rel_id) in rel_ids.iter().enumerate() {
            let link = match rels.get(rel_id).filter(|rel| !rel.external) {
                Some(rel) => self.link(package, resolve_part(base, &rel.target), image_link)?,
                None => None,
            };
            if link.is_none() {
                push_warning(warnings, DocWarning::ImagesOmitted);
            }
            html = html.replace(
                &format!("{IMAGE_MARK}{index}{IMAGE_MARK}"),
                &escape_attr(link.as_deref().unwrap_or_default()),
            );
        }
        Ok(html)
    }

    fn link(
        &mut self,
        package: &mut Package<'_>,
        path: String,
        image_link: &mut dyn FnMut(usize, &str) -> String,
    ) -> Result<Option<String>, DocImportError> {
        if let Some(link) = self.links.get(&path) {
            return Ok(link.clone());
        }
        let ext = path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .filter(|ext| !UNRENDERABLE_IMAGES.contains(&ext.as_str()));
        let link = match ext {
            Some(ext) => match package.bytes(&path) {
                Ok(Some(bytes)) => {
                    let link = image_link(self.images.len(), &ext);
                    self.images.push(EmbeddedImage {
                        link: link.clone(),
                        bytes,
                    });
                    Some(link)
                }
                Err(DocImportError::TooLarge) => return Err(DocImportError::TooLarge),
                // 单张图坏了不拖累整篇。
                Ok(None) | Err(_) => None,
            },
            None => None,
        };
        self.links.insert(path, link.clone());
        Ok(link)
    }
}

/// 生成的 HTML → Markdown，经粘贴网页同一套转换；转换时的损失记进 `warnings`。
pub(crate) fn to_markdown(html: &str, warnings: &mut Vec<DocWarning>) -> String {
    let paste = luna_vault::html_paste::convert_html_with(html, true);
    for warning in paste.warnings {
        match warning {
            luna_vault::html_paste::PasteWarning::ImagesOmitted => {
                push_warning(warnings, DocWarning::ImagesOmitted);
            }
            luna_vault::html_paste::PasteWarning::ComplexTable => {
                push_warning(warnings, DocWarning::TableFlattened);
            }
            _ => {}
        }
    }
    crate::tidy_escapes(&paste.markdown)
}

// ---- 属性与 XML 小工具 ----

/// 按本地名取属性值（忽略前缀：`w:val` / `r:embed` 等）。
pub(crate) fn attr(e: &BytesStart<'_>, local: &[u8]) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        (a.key.local_name().as_ref() == local)
            .then(|| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
    })
}

/// 依次交出 XML 事件（开始 / 空元素 / 结束 / 文字）；文字已解开实体。
/// `Open` / `Close` 的第二个值为真表示空元素（`<a/>`）：它不加深 XML 层级。
pub(crate) enum Node<'a> {
    Open(BytesStart<'a>, bool),
    Close(Vec<u8>, bool),
    Text(String),
}

pub(crate) fn for_each_node(
    xml: &str,
    mut visit: impl FnMut(Node<'_>),
) -> Result<(), DocImportError> {
    let mut reader = Reader::from_str(xml);
    loop {
        let event = reader
            .read_event()
            .map_err(|e| DocImportError::Corrupt(e.to_string()))?;
        match event {
            Event::Start(e) => visit(Node::Open(e, false)),
            Event::Empty(e) => {
                let name = e.name().as_ref().to_vec();
                visit(Node::Open(e, true));
                visit(Node::Close(name, true));
            }
            Event::End(e) => visit(Node::Close(e.name().as_ref().to_vec(), false)),
            Event::Text(t) => {
                let text = t
                    .xml10_content()
                    .map_err(|e| DocImportError::Corrupt(e.to_string()))?;
                visit(Node::Text(text.into_owned()));
            }
            Event::CData(t) => {
                visit(Node::Text(String::from_utf8_lossy(&t).into_owned()));
            }
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref() {
                    Ok(Some(ch)) => Some(ch.to_string()),
                    _ => match r.decode().ok().as_deref() {
                        Some("lt") => Some("<".into()),
                        Some("gt") => Some(">".into()),
                        Some("amp") => Some("&".into()),
                        Some("quot") => Some("\"".into()),
                        Some("apos") => Some("'".into()),
                        _ => None,
                    },
                };
                if let Some(text) = resolved {
                    visit(Node::Text(text));
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

pub(crate) fn local(name: &[u8]) -> &[u8] {
    name.rsplit(|b| *b == b':').next().unwrap_or(name)
}

pub(crate) fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn escape_attr(text: &str) -> String {
    escape_text(text).replace('"', "&quot;")
}

// ---- 关系 ----

#[derive(Default)]
pub(crate) struct Rel {
    pub(crate) target: String,
    pub(crate) external: bool,
    /// 关系类型（URI，末段是种类：`…/notesSlide`、`…/comments`）。
    pub(crate) kind: String,
}

fn parse_rels(xml: &str) -> HashMap<String, Rel> {
    let mut rels = HashMap::new();
    let _ = for_each_node(xml, |node| {
        if let Node::Open(e, _) = node {
            if local(e.name().as_ref()) == b"Relationship" {
                if let (Some(id), Some(target)) = (attr(&e, b"Id"), attr(&e, b"Target")) {
                    let external = attr(&e, b"TargetMode").as_deref() == Some("External");
                    let kind = attr(&e, b"Type").unwrap_or_default();
                    rels.insert(
                        id,
                        Rel {
                            target,
                            external,
                            kind,
                        },
                    );
                }
            }
        }
    });
    rels
}

// ---- 段落与列表 ----

/// 一段里的一截：同样粗斜体的相邻文字并成一截（Word 常把一句话拆成十几个 run）。
struct Segment {
    bold: bool,
    italic: bool,
    /// 已转义的 HTML。
    html: String,
    /// 链接的起止标签等原样 HTML：不与前后合并、不加粗斜体。
    raw: bool,
}

#[derive(Default)]
pub(crate) struct Para {
    pub(crate) style: Option<String>,
    pub(crate) num_id: Option<String>,
    pub(crate) level: u8,
    segments: Vec<Segment>,
}

impl Para {
    pub(crate) fn push_run(&mut self, bold: bool, italic: bool, html: String) {
        if html.is_empty() {
            return;
        }
        if let Some(last) = self.segments.last_mut() {
            if !last.raw && last.bold == bold && last.italic == italic {
                last.html.push_str(&html);
                return;
            }
        }
        self.segments.push(Segment {
            bold,
            italic,
            html,
            raw: false,
        });
    }

    pub(crate) fn push_raw(&mut self, html: String) {
        self.segments.push(Segment {
            bold: false,
            italic: false,
            html,
            raw: true,
        });
    }

    /// 段内 HTML；粗斜体标签收在文字两侧的空白之内（`** a **` 在 Markdown 里不成立）。
    pub(crate) fn inline_html(&self) -> String {
        let mut out = String::new();
        for segment in &self.segments {
            if segment.raw || !(segment.bold || segment.italic) {
                out.push_str(&segment.html);
                continue;
            }
            let trimmed = segment.html.trim();
            if trimmed.is_empty() {
                out.push_str(&segment.html);
                continue;
            }
            let lead = &segment.html[..segment.html.len() - segment.html.trim_start().len()];
            let tail = &segment.html[segment.html.trim_end().len()..];
            out.push_str(lead);
            let (open, close) = match (segment.bold, segment.italic) {
                (true, true) => ("<strong><em>", "</em></strong>"),
                (true, false) => ("<strong>", "</strong>"),
                _ => ("<em>", "</em>"),
            };
            out.push_str(open);
            out.push_str(trimmed);
            out.push_str(close);
            out.push_str(tail);
        }
        out.trim().to_owned()
    }
}

/// [`Block::Para`] 的 `list` 不指向编号表、直接写明有序还是无序时用的键（演示文稿没有编号表）。
pub(crate) const ORDERED: &str = "ol";
pub(crate) const BULLETED: &str = "ul";

pub(crate) enum Block {
    Para {
        style: Option<String>,
        list: Option<(String, u8)>,
        html: String,
    },
    Table(Vec<Vec<String>>),
}

/// 块 → HTML：列表按级别嵌套，表格首行作表头。`heading` = 样式对应的标题级别，`ordered` = 这个
/// 编号的这一级是不是有序。
pub(crate) fn render(
    blocks: &[Block],
    heading: impl Fn(&str) -> Option<u8>,
    ordered: impl Fn(&str, u8) -> bool,
) -> String {
    let mut out = String::new();
    // 打开着的列表：每层的结束标签。
    let mut lists: Vec<&'static str> = Vec::new();
    let close_lists = |out: &mut String, lists: &mut Vec<&'static str>, keep: usize| {
        while lists.len() > keep {
            let tag = lists.pop().unwrap_or("</ul>");
            out.push_str("</li>");
            out.push_str(tag);
        }
    };
    for block in blocks {
        match block {
            Block::Para {
                style,
                list: Some((num_id, level)),
                html,
            } if style.as_deref().and_then(&heading).is_none() => {
                let depth = usize::from(*level) + 1;
                close_lists(&mut out, &mut lists, depth);
                if lists.len() == depth {
                    // 同一级换了种类（圆点 ↔ 编号）就另起一个列表。
                    if (lists[depth - 1] == "</ol>") == ordered(num_id, *level) {
                        out.push_str("</li>");
                    } else {
                        close_lists(&mut out, &mut lists, depth - 1);
                    }
                }
                while lists.len() < depth {
                    let lvl = u8::try_from(lists.len()).unwrap_or(u8::MAX);
                    if ordered(num_id, lvl) {
                        out.push_str("<ol>");
                        lists.push("</ol>");
                    } else {
                        out.push_str("<ul>");
                        lists.push("</ul>");
                    }
                }
                out.push_str("<li>");
                out.push_str(html);
            }
            Block::Para { style, html, .. } => {
                close_lists(&mut out, &mut lists, 0);
                match style.as_deref().and_then(&heading) {
                    Some(level) => out.push_str(&format!("<h{level}>{html}</h{level}>")),
                    None => out.push_str(&format!("<p>{html}</p>")),
                }
            }
            Block::Table(rows) => {
                close_lists(&mut out, &mut lists, 0);
                out.push_str("<table>");
                for (index, row) in rows.iter().enumerate() {
                    let tag = if index == 0 { "th" } else { "td" };
                    out.push_str("<tr>");
                    for cell in row {
                        out.push_str(&format!("<{tag}>{cell}</{tag}>"));
                    }
                    out.push_str("</tr>");
                }
                out.push_str("</table>");
            }
        }
    }
    close_lists(&mut out, &mut lists, 0);
    out
}

/// 测试用：把几个零件拼成一个 Office 包。
#[cfg(test)]
pub(crate) fn zip_of(parts: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let mut buf = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut buf);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in parts {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    buf.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_that_together_inflate_too_far_are_refused_even_as_images() {
        let bytes = zip_of(&[("a/1.png", b"12"), ("a/2.png", b"34"), ("a/3.png", b"5")]);
        let mut package = Package::open(&bytes).unwrap();
        package.remaining = 3;
        assert_eq!(package.bytes("a/1.png"), Ok(Some(b"12".to_vec())));
        let rels = parse_rels("<R><Relationship Id=\"r\" Target=\"2.png\"/></R>");
        let placed = ImageSink::default().place(
            &mut package,
            image_tag(0, ""),
            &["r".into()],
            &rels,
            "a",
            &mut |_, _| unreachable!("没解出来的图不要落点"),
            &mut Vec::new(),
        );
        assert_eq!(placed, Err(DocImportError::TooLarge));
        assert_eq!(package.bytes("a/3.png"), Ok(Some(b"5".to_vec())));
    }
}
