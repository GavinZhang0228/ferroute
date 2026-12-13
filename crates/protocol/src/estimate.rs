/// 粗略估算 token 数：ASCII 字符约 4 个算 1 个 token，其他字符（中文等）按 1 个算。
///
/// 只在上游没有返回 usage 时兜底使用，用量记录里会标记为估算值。
/// 以后可以换成 tiktoken-rs 这类真正的分词器。
#[derive(Debug, Default, Clone, Copy)]
pub struct TokenEstimator {
    ascii: u64,
    other: u64,
}

impl TokenEstimator {
    pub fn feed(&mut self, text: &str) {
        for c in text.chars() {
            if c.is_ascii() {
                self.ascii += 1;
            } else {
                self.other += 1;
            }
        }
    }

    pub fn tokens(&self) -> u64 {
        self.ascii.div_ceil(4) + self.other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_ascii_and_cjk() {
        let mut est = TokenEstimator::default();
        est.feed("hello world"); // 11 个 ASCII 字符 → 3
        est.feed("你好"); // 2 个汉字 → 2
        assert_eq!(est.tokens(), 5);
    }
}
