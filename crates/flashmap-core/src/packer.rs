use std::sync::OnceLock;
use tiktoken_rs::{CoreBPE, cl100k_base};

static TOKENIZER: OnceLock<Result<CoreBPE, String>> = OnceLock::new();

pub struct ContextPacker {
    token_budget: usize,
}

impl ContextPacker {
    pub fn new(token_budget: usize) -> Self {
        Self { token_budget }
    }

    pub fn estimated_tokens(text: &str) -> usize {
        match cl100k_base() {
            Ok(bpe) => bpe.encode_with_special_tokens(text).len(),
            Err(_) => text.chars().count().div_ceil(4),
        }
    }

    pub fn exact_tokens(text: &str) -> Result<usize, String> {
        TOKENIZER
            .get_or_init(|| cl100k_base().map_err(|error| error.to_string()))
            .as_ref()
            .map(|bpe| bpe.encode_with_special_tokens(text).len())
            .map_err(Clone::clone)
    }

    pub fn pack(&self, sections: &[(&str, &str)]) -> String {
        let mut output = String::new();
        let mut used = 0;

        for (heading, body) in sections {
            let section = format!("## {heading}\n{body}\n\n");
            let cost = Self::estimated_tokens(&section);
            if used + cost > self.token_budget {
                break;
            }
            output.push_str(&section);
            used += cost;
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packer_respects_budget_and_is_deterministic() {
        let packer = ContextPacker::new(20);
        let sections = [("A", "short body"), ("B", "another body")];
        let first = packer.pack(&sections);
        let second = packer.pack(&sections);
        assert_eq!(first, second);
        assert!(ContextPacker::estimated_tokens(&first) <= 20);
    }
}
