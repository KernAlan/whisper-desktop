//! Punctuation-only clean-up. The words are the user's: if the model drops or
//! rewrites any, the raw transcript is pasted instead.

use crate::log::log;
use reqwest::blocking::Client;
use std::time::Duration;

const MODEL: &str = "openai/gpt-oss-20b";
const MAX_WORDS: usize = 3000;
const RULES: &str = "You punctuate dictated speech. You do not edit it.
Copy every word through in the same order. Add punctuation and capitalization. Fix spelling.
Return the result as a single paragraph on one line. Never add a line break or a blank line: the text is pasted into whatever field the user is typing in, where a newline can send the message. Only keep line breaks if the user dictated an explicit list.
Delete only: 'um', 'uh', 'er', 'ah', 'hmm', and an immediately repeated word or false start.
Keep every other word, including 'right', 'yeah', 'so', 'well', 'like', 'you know', 'I mean', 'maybe', 'sort of', 'actually', 'honestly', 'and so on'.
Never reword, condense, merge, split, reorder, or drop a clause. Never swap a word for a synonym. Never add anything.
Leave rambling sentences rambling. Return only the punctuated text.";

pub fn polish(client: &Client, groq: &str, raw: &str, terms: &[String]) -> String {
    if raw.split_whitespace().count() > MAX_WORDS {
        return raw.to_string();
    }
    match request(client, groq, raw, terms) {
        Ok(text) if keeps_words(raw, &text) => text,
        Ok(_) => {
            log!("polish changed the words; pasting the raw transcript");
            raw.to_string()
        }
        Err(error) => {
            log!("polish failed: {error}");
            raw.to_string()
        }
    }
}

fn request(client: &Client, key: &str, raw: &str, terms: &[String]) -> Result<String, String> {
    let mut rules = RULES.to_string();
    if !terms.is_empty() {
        rules.push_str(&format!("\nSpell these terms exactly: {}.", terms.join(", ")));
    }
    let response = client
        .post("https://api.groq.com/openai/v1/chat/completions")
        .bearer_auth(key)
        // A slow clean-up is worse than none.
        .timeout(Duration::from_secs(4))
        .json(&serde_json::json!({
            "model": MODEL,
            "temperature": 0,
            "reasoning_effort": "low",
            "reasoning_format": "hidden",
            "messages": [
                { "role": "system", "content": rules },
                { "role": "user", "content": raw }
            ]
        }))
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let value: serde_json::Value = response.json().map_err(|e| e.to_string())?;
    value["choices"][0]["message"]["content"]
        .as_str()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .ok_or_else(|| "empty reply".into())
}

fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c == '-' || c == '—')
        .map(|w| w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase())
        .filter(|w| !w.is_empty() && !["um", "uh", "er", "ah", "hmm", "hm"].contains(&w.as_str()))
        .collect();
    out.dedup();
    out
}

/// At least 98% of the words survive in order, and little is added.
fn keeps_words(raw: &str, polished: &str) -> bool {
    let (a, b) = (words(raw), words(polished));
    // Longest common subsequence, one row at a time.
    let mut row = vec![0usize; b.len() + 1];
    for x in &a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { above.max(row[j]) };
            diagonal = above;
        }
    }
    let kept = row[b.len()];
    a.len() - kept <= a.len() / 50 && b.len() - kept <= 1 + a.len() / 50
}

#[cfg(test)]
mod tests {
    use super::keeps_words;

    #[test]
    fn punctuation_and_filler_pass_but_rewrites_do_not() {
        assert!(keeps_words("um so we we ship it friday", "So we ship it Friday."));
        assert!(!keeps_words("maybe we could ship it friday", "We ship Friday."));
        assert!(!keeps_words("call bob", "I will call Bob for you."));
    }
}
