//! 附件内容的传输解码。按段从服务器取回时，段的边界可能落在任何位置（base64 的四字符组中间、
//! quoted-printable 的 `=` 和换行之间），所以两种解码都写成状态机，切开喂进去和整段喂进去结果一样。
//!
//! 都是宽松处理：base64 忽略字母表以外的字节；quoted-printable 的非法转义原样保留。
//! 不像 mail-parser 那样遇错就整段放弃，附件里一处小毛病不该让整个文件存不下来。

/// 部件的传输编码。7bit、8bit、binary 和不认识的编码都原样输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transfer {
    Identity,
    Base64,
    QuotedPrintable,
}

pub(crate) enum TransferDecoder {
    Identity,
    Base64 { acc: u32, sextets: u8 },
    QuotedPrintable(Qp),
}

/// quoted-printable 读到哪里了。
#[derive(Default)]
pub(crate) struct Qp {
    state: QpState,
    /// 还不知道是不是行尾空白的空格和制表符
    spaces: Vec<u8>,
}

#[derive(Default, Clone, Copy)]
enum QpState {
    #[default]
    Text,
    /// 读到了 `=`
    Escape,
    /// 读到了 `=` 和一个十六进制数字
    Hex(u8),
    /// 读到了 `=` 和回车，或 `=` 后面的空白（软换行之前允许有空白）
    Soft,
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn sextet(b: u8) -> Option<u32> {
    Some(match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

impl TransferDecoder {
    pub(crate) fn new(transfer: Transfer) -> Self {
        match transfer {
            Transfer::Identity => Self::Identity,
            Transfer::Base64 => Self::Base64 { acc: 0, sextets: 0 },
            Transfer::QuotedPrintable => Self::QuotedPrintable(Qp::default()),
        }
    }

    pub(crate) fn push(&mut self, input: &[u8], out: &mut Vec<u8>) {
        match self {
            Self::Identity => out.extend_from_slice(input),
            Self::Base64 { acc, sextets } => {
                for &b in input {
                    if b == b'=' {
                        // 补位符：把凑了一半的那组吐出来。和 mail-parser 一样之后接着解，
                        // 几段 base64 首尾相接的邮件也能还原
                        flush_base64(acc, sextets, out);
                        continue;
                    }
                    let Some(v) = sextet(b) else { continue };
                    *acc = (*acc << 6) | v;
                    *sextets += 1;
                    if *sextets == 4 {
                        out.extend_from_slice(&acc.to_be_bytes()[1..]);
                        *acc = 0;
                        *sextets = 0;
                    }
                }
            }
            Self::QuotedPrintable(qp) => {
                for &b in input {
                    qp.step(b, out);
                }
            }
        }
    }

    pub(crate) fn finish(&mut self, out: &mut Vec<u8>) {
        match self {
            Self::Identity => {}
            Self::Base64 { acc, sextets } => flush_base64(acc, sextets, out),
            Self::QuotedPrintable(qp) => {
                match qp.state {
                    // 结尾的 `=`：部件内容到边界前的换行为止，那个换行属于分隔线，这是软换行
                    QpState::Escape | QpState::Soft => {}
                    QpState::Hex(digit) => out.extend_from_slice(&[b'=', digit]),
                    QpState::Text => {}
                }
                // 最后一行的行尾空白是传输时加的，和换行前的一样删掉
                qp.spaces.clear();
                qp.state = QpState::Text;
            }
        }
    }
}

fn flush_base64(acc: &mut u32, sextets: &mut u8, out: &mut Vec<u8>) {
    match *sextets {
        2 => out.push((*acc >> 4) as u8),
        3 => out.extend_from_slice(&((*acc >> 2) as u16).to_be_bytes()),
        _ => {}
    }
    *acc = 0;
    *sextets = 0;
}

impl Qp {
    fn step(&mut self, b: u8, out: &mut Vec<u8>) {
        match self.state {
            QpState::Text => match b {
                b'=' => {
                    out.append(&mut self.spaces);
                    self.state = QpState::Escape;
                }
                b' ' | b'\t' => self.spaces.push(b),
                b'\r' | b'\n' => {
                    // 换行前的行尾空白删掉
                    self.spaces.clear();
                    out.push(b);
                }
                _ => {
                    out.append(&mut self.spaces);
                    out.push(b);
                }
            },
            QpState::Escape => match b {
                b'\n' => self.state = QpState::Text,
                b'\r' => self.state = QpState::Soft,
                b' ' | b'\t' => {
                    self.spaces.push(b);
                    self.state = QpState::Soft;
                }
                _ if hex(b).is_some() => self.state = QpState::Hex(b),
                _ => {
                    // 非法转义原样保留，这个字节照常处理
                    out.push(b'=');
                    self.state = QpState::Text;
                    self.step(b, out);
                }
            },
            QpState::Hex(first) => {
                self.state = QpState::Text;
                match (hex(first), hex(b)) {
                    (Some(high), Some(low)) => out.push(high << 4 | low),
                    _ => {
                        out.extend_from_slice(&[b'=', first]);
                        self.step(b, out);
                    }
                }
            }
            QpState::Soft => match b {
                b'\n' => {
                    self.spaces.clear();
                    self.state = QpState::Text;
                }
                b'\r' => {}
                b' ' | b'\t' => self.spaces.push(b),
                _ => {
                    // `=` 后面跟着空白却没有换行：不是软换行，`=` 和空白原样保留
                    out.push(b'=');
                    out.append(&mut self.spaces);
                    self.state = QpState::Text;
                    self.step(b, out);
                }
            },
        }
    }
}

/// 解码后有多少字节，不留内容。
pub(crate) fn decoded_len(input: &[u8], transfer: Transfer) -> u64 {
    if transfer == Transfer::Identity {
        return input.len() as u64;
    }
    let mut decoder = TransferDecoder::new(transfer);
    let mut total = 0u64;
    let mut buf = Vec::with_capacity(64 * 1024);
    for chunk in input.chunks(64 * 1024) {
        decoder.push(chunk, &mut buf);
        total += buf.len() as u64;
        buf.clear();
    }
    decoder.finish(&mut buf);
    total + buf.len() as u64
}
