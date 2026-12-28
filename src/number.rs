//! Writing numbers for people.

/// `count` with a comma between its thousands, as in 12,345.
pub fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_are_set_apart() {
        let written = [0, 7, 999, 1000, 45_678, 100_000, 1_234_567].map(grouped);
        assert_eq!(
            written,
            ["0", "7", "999", "1,000", "45,678", "100,000", "1,234,567"]
        );
    }
}
