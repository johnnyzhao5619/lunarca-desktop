//! SSE 字节流 → 帧（纯解析，不碰网络）。按空行切帧，`event:` / `data:` / `id:` 逐行收；以 `:` 开头的
//! 注释行（保活）忽略。同步提示流与会议分身订阅共用；各自按事件名解码 `data`。

/// 一帧。没有 `event:` 行的帧名为 `message`（SSE 规范的缺省）；只有注释的帧不产出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: String,
    pub data: String,
    pub id: Option<String>,
}

/// 跨网络分段累积字节，按空行切出完整帧。
#[derive(Debug, Default)]
pub struct SseBuffer {
    buffer: Vec<u8>,
}

impl SseBuffer {
    /// 收下一段字节，返回这段字节补齐的全部帧（按到达顺序）。
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseFrame> {
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some((end, sep)) = frame_end(&self.buffer) {
            let frame: Vec<u8> = self.buffer.drain(..end + sep).take(end).collect();
            if let Some(frame) = parse_frame(&String::from_utf8_lossy(&frame)) {
                out.push(frame);
            }
        }
        out
    }
}

/// 第一处空行（`\n\n` 或 `\r\n\r\n`）：（帧尾，分隔符长度）。
fn frame_end(buffer: &[u8]) -> Option<(usize, usize)> {
    let lf = buffer
        .windows(2)
        .position(|w| w == b"\n\n")
        .map(|at| (at, 2));
    let crlf = buffer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| (at, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

fn parse_frame(frame: &str) -> Option<SseFrame> {
    let mut event = None;
    let mut data: Option<String> = None;
    let mut id = None;
    for line in frame.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with(':') || line.is_empty() {
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => event = Some(value.to_owned()),
            "data" => {
                let data = data.get_or_insert_with(String::new);
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(value);
            }
            "id" => id = Some(value.to_owned()),
            _ => {}
        }
    }
    if event.is_none() && data.is_none() && id.is_none() {
        return None;
    }
    Some(SseFrame {
        event: event.unwrap_or_else(|| "message".to_owned()),
        data: data.unwrap_or_default(),
        id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_arbitrary_splits_and_comments_yield_nothing() {
        let mut buffer = SseBuffer::default();
        assert!(buffer.push(b": keep-alive\n\nevent: rec").is_empty());
        let frames = buffer.push(b"eipt\nid: 7\ndata: {\"a\":1}\r\n\r\ndata: x\n\n");
        assert_eq!(
            frames,
            vec![
                SseFrame {
                    event: "receipt".into(),
                    data: "{\"a\":1}".into(),
                    id: Some("7".into()),
                },
                SseFrame {
                    event: "message".into(),
                    data: "x".into(),
                    id: None,
                },
            ]
        );
    }
}
