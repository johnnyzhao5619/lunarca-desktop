//! macOS 文字识别（Vision `VNRecognizeTextRequest`）：截屏翻译（PRD-01-007）与 PDF 扫描页
//! （PRD-06-065）共用同一套识别参数，只是图的来处不同。
//!
//! **本地、离线、零新增依赖**：Vision 是系统内置框架，识别全程不出设备（TDD-12 隐私铁律）；
//! 调用走既有 `objc2::msg_send`（与 permissions.rs 的 `AVCaptureDevice` 同一模式），不引入
//! `objc2-vision` 等新 crate（ADR-005 License 面零扩张）。
//!
//! ⚠ **运行时只能真机验**：headless 仅保证编译；识别质量、语言自动检测需 macOS 桌面实测。

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, sel};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize, CFURL};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality, CGPDFBox, CGPDFDocument, CGPDFPage,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSString, NSURL};
use std::path::Path;

#[link(name = "Vision", kind = "framework")]
extern "C" {}

/// `VNRequestTextRecognitionLevelAccurate`（Vision 头文件枚举值 0；截屏翻译取准确优先，
/// 单张静态图无实时性约束）。
const RECOGNITION_LEVEL_ACCURATE: isize = 0;

/// 识别语言提示（BCP-47，Vision `recognitionLanguages`）。macOS 13+ 由
/// `automaticallyDetectsLanguage` 自动检测、本表仅作提示；旧系统无自动检测时按本表识别。
/// 覆盖弹窗翻译内置模板语种（中/英/日/韩，`luna-core::builtin_presets`）+ 繁体变体。
const RECOGNITION_LANGUAGE_HINTS: &[&str] = &["zh-Hans", "zh-Hant", "en-US", "ja-JP", "ko-KR"];

/// 把 Vision 识别出的行拼为翻译源文本：按观测顺序（Vision 阅读序）逐行换行连接。
///
/// 保留行结构（PRD-01 §5「多段/含格式文本的结构保真」）——行合并/断句交给下游 LLM，
/// 这里不做启发式黏行，避免把表格/列表压平。纯逻辑，可单测。
#[must_use]
pub fn join_recognized_lines(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 对磁盘上的截图文件跑 Vision 文字识别，返回拼接后的全文（无文字 → 空串）。
///
/// # Errors
/// 图片不可读 / Vision 请求失败时返回中文错误描述（不含用户内容，日志脱敏纪律）。
pub fn recognize_text_at_path(path: &Path) -> Result<String, String> {
    let path_str = path
        .to_str()
        .ok_or_else(|| "截图路径包含无效字符".to_string())?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));
    let options: Retained<NSDictionary> = NSDictionary::new();
    // SAFETY: Vision 为系统框架；`VNImageRequestHandler initWithURL:options:` 接受文件 URL 与
    // 空选项字典。alloc/init 遵循 objc2 selector family 内存语义（Retained 接管所有权）。
    let handler: Retained<AnyObject> = unsafe {
        let alloc: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
        msg_send![alloc, initWithURL: &*url, options: &*options]
    };
    recognize(&handler)
}

/// PDF 页按这个分辨率画成图，长边再夹进下面两个数（像素）：太小的页放大些好认，
/// 工程图那种大页不至于占掉几百 MB。
const PDF_DPI: f64 = 200.0;
const PDF_LONG_SIDE_MIN: f64 = 2000.0;
const PDF_LONG_SIDE_MAX: f64 = 5000.0;

/// 认 PDF 的第 `page` 页（从 1 起，ADR-164 ⑬）。没有字、页是坏的或画不出来都返回空串。
///
/// # Errors
/// PDF 打不开 / Vision 请求失败时返回中文错误描述（不含用户内容，日志脱敏纪律）。
pub fn recognize_pdf_page(path: &Path, page: usize) -> Result<String, String> {
    let url = CFURL::from_file_path(path).ok_or_else(|| "PDF 路径包含无效字符".to_string())?;
    let document = CGPDFDocument::with_url(Some(&url)).ok_or_else(|| "PDF 打不开".to_string())?;
    let Some(image) =
        CGPDFDocument::page(Some(&document), page).and_then(|page| draw_pdf_page(&page))
    else {
        return Ok(String::new());
    };
    let options: Retained<NSDictionary> = NSDictionary::new();
    // SAFETY: 同 `recognize_text_at_path`；`initWithCGImage:options:` 接受一张 CGImage。
    let handler: Retained<AnyObject> = unsafe {
        let alloc: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
        msg_send![alloc, initWithCGImage: &*image, options: &*options]
    };
    recognize(&handler)
}

/// 把一页画成白底灰度图，按页自己的 `/Rotate` 转正；页框是空的或细得没法认 → `None`。
fn draw_pdf_page(page: &CGPDFPage) -> Option<CFRetained<CGImage>> {
    let CGSize {
        mut width,
        mut height,
    } = CGPDFPage::box_rect(Some(page), CGPDFBox::CropBox).size;
    if CGPDFPage::rotation_angle(Some(page)) % 180 != 0 {
        std::mem::swap(&mut width, &mut height);
    }
    let long = width.max(height);
    let scale = (long * PDF_DPI / 72.0).clamp(PDF_LONG_SIDE_MIN, PDF_LONG_SIDE_MAX) / long;
    let (columns, rows) = ((width * scale) as usize, (height * scale) as usize);
    // 坏的页框会算出 0 或 NaN（转成整数也是 0）；几个像素宽的条 Vision 会直接报错。
    if columns < 16 || rows < 16 {
        return None;
    }
    let gray = CGColorSpace::new_device_gray()?;
    // SAFETY: `data` 传空指针 = 由 CoreGraphics 自己分配；8 位灰度、无透明通道是文档列出的合法组合。
    let context = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            columns,
            rows,
            8,
            0,
            Some(&gray),
            CGImageAlphaInfo::None.0,
        )
    }?;
    let context = Some(&*context);
    let bounds = |width: f64, height: f64| CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize { width, height },
    };
    CGContext::set_gray_fill_color(context, 1.0, 1.0);
    CGContext::fill_rect(context, bounds(columns as f64, rows as f64));
    CGContext::set_interpolation_quality(context, CGInterpolationQuality::High);
    // `drawing_transform` 只缩小、不放大：先自己放大，再让它按原大小摆正。
    CGContext::scale_ctm(context, scale, scale);
    CGContext::concat_ctm(
        context,
        CGPDFPage::drawing_transform(
            Some(page),
            CGPDFBox::CropBox,
            bounds(width, height),
            0,
            true,
        ),
    );
    CGContext::draw_pdf_page(context, Some(page));
    CGBitmapContextCreateImage(context)
}

/// 对一张已经交给 Vision 的图跑文字识别，按行拼好（无文字 → 空串）。
fn recognize(handler: &AnyObject) -> Result<String, String> {
    // SAFETY: `VNRecognizeTextRequest init` 无参构造，内存语义同上。
    let request: Retained<AnyObject> = unsafe {
        let alloc: Allocated<AnyObject> = msg_send![class!(VNRecognizeTextRequest), alloc];
        msg_send![alloc, init]
    };

    // SAFETY: 三个 setter 均为 VNRecognizeTextRequest 公开属性；`automaticallyDetectsLanguage`
    // 是 macOS 13+ 新增，先 respondsToSelector 探测（老系统回退语言提示表）。
    unsafe {
        let _: () = msg_send![&*request, setRecognitionLevel: RECOGNITION_LEVEL_ACCURATE];
        let _: () = msg_send![&*request, setUsesLanguageCorrection: true];
        let langs: Vec<Retained<NSString>> = RECOGNITION_LANGUAGE_HINTS
            .iter()
            .map(|lang| NSString::from_str(lang))
            .collect();
        let lang_array = NSArray::from_retained_slice(&langs);
        let _: () = msg_send![&*request, setRecognitionLanguages: &*lang_array];
        let auto_detect: bool =
            msg_send![&*request, respondsToSelector: sel!(setAutomaticallyDetectsLanguage:)];
        if auto_detect {
            let _: () = msg_send![&*request, setAutomaticallyDetectsLanguage: true];
        }
    }

    // SAFETY: `performRequests:error:` 同步执行请求数组；`error: _` 由 objc2 转换为 Result。
    let outcome: Result<(), Retained<NSError>> = unsafe {
        let requests = NSArray::from_retained_slice(std::slice::from_ref(&request));
        msg_send![handler, performRequests: &*requests, error: _]
    };
    outcome.map_err(|e| format!("Vision 文字识别失败：{}", e.localizedDescription()))?;

    // SAFETY: `results` 返回 NSArray<VNRecognizedTextObservation>；`topCandidates:1` 返回
    // NSArray<VNRecognizedText>；`string` 为其文本属性。均为只读访问。
    let lines: Vec<String> = unsafe {
        let results: Option<Retained<NSArray<AnyObject>>> = msg_send![&*request, results];
        results.map_or_else(Vec::new, |observations| {
            observations
                .to_vec()
                .into_iter()
                .filter_map(|observation| {
                    let candidates: Retained<NSArray<AnyObject>> =
                        msg_send![&*observation, topCandidates: 1_usize];
                    let best: Option<Retained<AnyObject>> = msg_send![&*candidates, firstObject];
                    best.map(|candidate| {
                        let text: Retained<NSString> = msg_send![&*candidate, string];
                        text.to_string()
                    })
                })
                .collect()
        })
    };

    Ok(join_recognized_lines(&lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_keeps_line_structure_and_drops_blank_lines() {
        let lines = vec![
            "  Hello world ".to_string(),
            String::new(),
            "第二行".to_string(),
            "   ".to_string(),
            "third".to_string(),
        ];
        assert_eq!(join_recognized_lines(&lines), "Hello world\n第二行\nthird");
    }

    #[test]
    fn join_empty_observations_yields_empty_string() {
        assert_eq!(join_recognized_lines(&[]), "");
    }

    /// 真画、真认：正着的页、`/Rotate 90` 的横放页、空白页、页框坏掉的页，超大的页，和不存在的一页。
    #[test]
    fn pdf_pages_are_drawn_upright_and_recognized() {
        let text = "BT /F 28 Tf 60 500 Td (Warehouse count 2026) Tj ET";
        // 内容逆时针转 90 度画，再靠 /Rotate 90 转回来——扫描仪横放进纸就是这样。
        let sideways = "q 0 1 -1 0 595 0 cm BT /F 28 Tf 60 300 Td (Shelf R-12 approved) Tj ET Q";
        let pages = [
            ("[0 0 595 842]", 0, text),
            ("[0 0 595 842]", 90, sideways),
            ("[0 0 595 842]", 0, ""),
            ("[0 0 0 0]", 0, text),
            ("[0 0 9000 6000]", 0, ""),
        ];
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!(
                "<< /Type /Pages /Count {} /Kids [{}] >>",
                pages.len(),
                (0..pages.len())
                    .map(|i| format!("{} 0 R ", 4 + i * 2))
                    .collect::<String>()
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        for (i, (media, rotate, ops)) in pages.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox {media} /Rotate {rotate} \
                 /Resources << /Font << /F 3 0 R >> >> /Contents {} 0 R >>",
                5 + i * 2
            ));
            objects.push(format!(
                "<< /Length {} >>\nstream\n{ops}\nendstream",
                ops.len()
            ));
        }
        let mut pdf = "%PDF-1.4\n".to_owned();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let xref = pdf.len();
        pdf += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for offset in offsets {
            pdf += &format!("{offset:010} 00000 n \n");
        }
        pdf += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("扫描 件.pdf");
        std::fs::write(&path, pdf).unwrap();

        let page = |n| recognize_pdf_page(&path, n).unwrap();
        assert_eq!(page(1), "Warehouse count 2026");
        assert_eq!(page(2), "Shelf R-12 approved");
        assert_eq!((page(3), page(4), page(7)), Default::default());

        // Vision 认得横着的字，只看文字分不出有没有转正：直接看画出来的图多大。
        let document = CGPDFDocument::with_url(CFURL::from_file_path(&path).as_deref()).unwrap();
        let size = |n| {
            let page = CGPDFDocument::page(Some(&document), n).unwrap();
            draw_pdf_page(&page)
                .map(|image| (CGImage::width(Some(&image)), CGImage::height(Some(&image))))
        };
        assert_eq!(size(1), Some((1652, 2338)));
        assert_eq!(size(2), Some((2338, 1652)));
        assert_eq!(size(5), Some((5000, 3333)));
        assert!(recognize_pdf_page(&dir.path().join("没有.pdf"), 1).is_err());
    }
}
