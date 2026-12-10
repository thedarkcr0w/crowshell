//! Local fuzzy matching for the launcher (spec §5: fuzzy local search, no cloud).

/// How well `name` matches `query`, higher is better; `None` when it does not match. An empty
/// query matches everything equally.
pub fn score(name: &str, query: &str) -> Option<u32> {
    let q: Vec<char> = query.trim().to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let qs: String = q.iter().collect();
    let ns: String = n.iter().collect();
    if ns.starts_with(&qs) {
        return Some(1000 - (n.len() - q.len()).min(200) as u32);
    }
    let word_starts: Vec<usize> = (0..n.len())
        .filter(|&i| i == 0 || !n[i - 1].is_alphanumeric())
        .collect();
    if word_starts
        .iter()
        .any(|&i| n[i..].iter().collect::<String>().starts_with(&qs))
    {
        return Some(800);
    }
    if let Some(pos) = ns.find(&qs) {
        return Some(600 - (pos as u32).min(100));
    }
    let initials: String = word_starts.iter().map(|&i| n[i]).collect();
    if initials.starts_with(&qs) {
        return Some(500);
    }
    // Subsequence, penalized by the gaps between matched letters.
    let mut gaps = 0u32;
    let mut last: Option<usize> = None;
    let mut qi = 0;
    for (i, c) in n.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            if let Some(l) = last {
                gaps += (i - l - 1) as u32;
            }
            last = Some(i);
            qi += 1;
        }
    }
    // Loose matches (letters scattered across the name) are noise: keep only tight ones.
    (qi == q.len() && gaps <= 2 * q.len() as u32).then(|| 300u32.saturating_sub(gaps * 10))
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn prefix_beats_word_beats_substring_beats_subsequence() {
        let prefix = score("Visual Studio Code", "vis").unwrap();
        let word = score("Microsoft Edge", "edge").unwrap();
        let sub = score("Notepad++", "pad").unwrap();
        let seq = score("Notepad", "ntpd").unwrap();
        assert!(
            prefix > word && word > sub && sub > seq,
            "{prefix} {word} {sub} {seq}"
        );
    }

    #[test]
    fn initials_match() {
        assert!(score("Visual Studio Code", "vsc").unwrap() >= 500);
    }

    #[test]
    fn case_and_spaces_are_ignored() {
        assert!(score("Brave", "  BRA ").is_some());
        assert_eq!(score("Brave", ""), Some(0));
    }

    #[test]
    fn non_matches_are_none() {
        assert_eq!(score("Discord", "xyz"), None);
        assert_eq!(score("Discord", "drc d"), None);
        assert_eq!(score("Windows PowerShell", "dis"), None);
    }

    /// Every letter of a long query is there, with many others between them: the last of all.
    #[test]
    fn a_loose_match_of_a_long_query_is_not_the_best() {
        let query: String = ('a'..='z').collect();
        let name: String = ('a'..='z').map(|c| format!("{c}00")).collect();
        assert!(score(&name, &query) < score("the alphabet", "bet"));
    }
}
