use std::collections::BTreeMap;

/// Home-row-first alphabet for ergonomic Vimium-style link hints (`a, s, d, f, ...`).
const HINT_ALPHABET: &[u8] = b"asdfghjklqwertyuiopzxcvbnm";

/// Generate `count` deterministic, unique, prefix-free alphabetic hint labels.
/// For `<= 26` links, assigns single letters (`a`, `s`, `d`, `f`, ...).
/// For `> 26` links, reserves the minimum number of trailing alphabet letters as
/// multi-letter prefixes so no 1-letter hint is ever a prefix of a multi-letter hint.
pub fn generate_hint_labels(count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }

    let base = HINT_ALPHABET.len();
    if count <= base {
        return HINT_ALPHABET[..count]
            .iter()
            .map(|&b| (b as char).to_string())
            .collect();
    }

    // Try 1- and 2-letter prefix-free set first: (base - p) singles + p * base doubles.
    let mut prefix_count = 1usize;
    while prefix_count < base {
        let capacity = (base - prefix_count) + prefix_count * base;
        if capacity >= count {
            return build_two_tier_labels(count, prefix_count);
        }
        prefix_count += 1;
    }

    // Fallback for extreme pages (> 676 visible links): pure fixed-width 3-letter codes.
    let mut labels = Vec::with_capacity(count);
    for &c1 in HINT_ALPHABET {
        for &c2 in HINT_ALPHABET {
            for &c3 in HINT_ALPHABET {
                labels.push(format!("{}{}{}", c1 as char, c2 as char, c3 as char));
                if labels.len() == count {
                    return labels;
                }
            }
        }
    }
    labels
}

fn build_two_tier_labels(count: usize, prefix_count: usize) -> Vec<String> {
    let base = HINT_ALPHABET.len();
    let single_count = base - prefix_count;
    let mut labels = Vec::with_capacity(count);

    for &b in &HINT_ALPHABET[..single_count] {
        labels.push((b as char).to_string());
        if labels.len() == count {
            return labels;
        }
    }

    for &p in &HINT_ALPHABET[single_count..] {
        for &second in HINT_ALPHABET {
            labels.push(format!("{}{}", p as char, second as char));
            if labels.len() == count {
                return labels;
            }
        }
    }

    labels
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HintInputResult {
    Selected { index: usize, label: String },
    Prefix { typed: String, matching: usize },
    Cancelled,
}

/// Pure state machine managing active hint label matching and cancellation.
#[derive(Debug, Clone)]
pub struct HintSession {
    labels: BTreeMap<String, usize>,
    typed: String,
}

impl HintSession {
    pub fn from_count(count: usize) -> Self {
        let generated = generate_hint_labels(count);
        let mut labels = BTreeMap::new();
        for (idx, label) in generated.into_iter().enumerate() {
            labels.insert(label, idx);
        }
        Self {
            labels,
            typed: String::new(),
        }
    }

    pub fn typed(&self) -> &str {
        &self.typed
    }

    pub fn label_count(&self) -> usize {
        self.labels.len()
    }

    pub fn feed_char(&mut self, ch: char) -> HintInputResult {
        if !ch.is_ascii_alphabetic() {
            return HintInputResult::Cancelled;
        }
        self.typed.push(ch.to_ascii_lowercase());

        if let Some(&index) = self.labels.get(&self.typed) {
            let label = self.typed.clone();
            return HintInputResult::Selected { index, label };
        }

        let matching = self
            .labels
            .keys()
            .filter(|label| label.starts_with(&self.typed))
            .count();
        if matching > 0 {
            HintInputResult::Prefix {
                typed: self.typed.clone(),
                matching,
            }
        } else {
            HintInputResult::Cancelled
        }
    }
}
