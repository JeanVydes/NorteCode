//! Strict, explicit decisions remain a regression case, not a live approval channel.
fn decision(input: &str, id: &str) -> Option<bool> {
    match input.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["allow", exact] if *exact == id => Some(true),
        ["deny", exact] if *exact == id => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_explicit_full_id_is_a_decision() {
        for text in ["", "yes", "allow", "deny wrong", "allow required extra"] {
            assert_eq!(super::decision(text, "required"), None);
        }
        assert_eq!(super::decision("deny required\n", "required"), Some(false));
        assert_eq!(super::decision("allow required\n", "required"), Some(true));
    }
}
