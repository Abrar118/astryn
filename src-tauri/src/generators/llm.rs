//! Streaming helpers for LLM output.

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";

/// Streaming filter that drops `<think>…</think>` spans (reasoning models like
/// phi4-mini-reasoning emit their chain of thought inline). Tags may be split
/// across arbitrary chunk boundaries, so a possible partial tag at the end of
/// the buffer is held back until the next push resolves it.
#[derive(Default)]
pub struct ThinkFilter {
    pending: String,
    in_think: bool,
}

/// Longest suffix of `s` that is a proper prefix of `tag` (candidate split tag).
fn partial_tag_suffix(s: &str, tag: &str) -> usize {
    let max = (tag.len() - 1).min(s.len());
    for take in (1..=max).rev() {
        if s.ends_with(&tag[..take]) {
            return take;
        }
    }
    0
}

impl ThinkFilter {
    /// Feed raw text; returns the visible (non-think) text it releases.
    pub fn push(&mut self, text: &str) -> String {
        self.pending.push_str(text);
        let mut out = String::new();
        loop {
            if self.in_think {
                match self.pending.find(THINK_CLOSE) {
                    Some(i) => {
                        self.pending.drain(..i + THINK_CLOSE.len());
                        self.in_think = false;
                    }
                    None => {
                        // Drop consumed think-text, keep only a possible split "</think>".
                        let keep = partial_tag_suffix(&self.pending, THINK_CLOSE);
                        let cut = self.pending.len() - keep;
                        self.pending.drain(..cut);
                        return out;
                    }
                }
            } else {
                match self.pending.find(THINK_OPEN) {
                    Some(i) => {
                        out.push_str(&self.pending[..i]);
                        self.pending.drain(..i + THINK_OPEN.len());
                        self.in_think = true;
                    }
                    None => {
                        let keep = partial_tag_suffix(&self.pending, THINK_OPEN);
                        let cut = self.pending.len() - keep;
                        out.push_str(&self.pending[..cut]);
                        self.pending.drain(..cut);
                        return out;
                    }
                }
            }
        }
    }

    /// Flush any held-back tail (a lone "<" that never became a tag).
    pub fn finish(&mut self) -> String {
        if self.in_think {
            self.pending.clear();
            return String::new();
        }
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn think_filter_strips_reasoning_span() {
        let mut f = ThinkFilter::default();
        let mut out = f.push("<think>step 1… step 2…</think>Answer: 42");
        out.push_str(&f.finish());
        assert_eq!(out, "Answer: 42");
    }

    #[test]
    fn think_filter_handles_tags_split_across_chunks() {
        let mut f = ThinkFilter::default();
        let mut out = String::new();
        for chunk in ["Hi <thi", "nk>secret", " stuff</thi", "nk> there"] {
            out.push_str(&f.push(chunk));
        }
        out.push_str(&f.finish());
        assert_eq!(out, "Hi  there");
    }

    #[test]
    fn think_filter_passes_lone_angle_bracket_through() {
        let mut f = ThinkFilter::default();
        let mut out = f.push("a < b and x <thin");
        out.push_str(&f.finish());
        assert_eq!(out, "a < b and x <thin");
    }

    #[test]
    fn think_filter_drops_unterminated_think() {
        let mut f = ThinkFilter::default();
        let mut out = f.push("<think>never closed…");
        out.push_str(&f.finish());
        assert_eq!(out, "");
    }
}
