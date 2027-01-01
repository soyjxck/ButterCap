//! Visual order for the short, unvocalized Arabic catalogue labels drawn
//! by epaint. Native Windows controls and user input keep logical text.

// Unicode Arabic Presentation Forms-B. Each group starts with the isolated
// glyph, then final, initial and medial forms where those exist.
fn forms(c: char, next: Option<char>) -> Option<(u32, u8)> {
    Some(match (c, next) {
        ('ل', Some('آ')) => (0xfef5, 2),
        ('ل', Some('أ')) => (0xfef7, 2),
        ('ل', Some('إ')) => (0xfef9, 2),
        ('ل', Some('ا')) => (0xfefb, 2),
        ('ء', _) => (0xfe80, 1),
        ('آ', _) => (0xfe81, 2),
        ('أ', _) => (0xfe83, 2),
        ('ؤ', _) => (0xfe85, 2),
        ('إ', _) => (0xfe87, 2),
        ('ئ', _) => (0xfe89, 4),
        ('ا', _) => (0xfe8d, 2),
        ('ب', _) => (0xfe8f, 4),
        ('ة', _) => (0xfe93, 2),
        ('ت', _) => (0xfe95, 4),
        ('ث', _) => (0xfe99, 4),
        ('ج', _) => (0xfe9d, 4),
        ('ح', _) => (0xfea1, 4),
        ('خ', _) => (0xfea5, 4),
        ('د', _) => (0xfea9, 2),
        ('ذ', _) => (0xfeab, 2),
        ('ر', _) => (0xfead, 2),
        ('ز', _) => (0xfeaf, 2),
        ('س', _) => (0xfeb1, 4),
        ('ش', _) => (0xfeb5, 4),
        ('ص', _) => (0xfeb9, 4),
        ('ض', _) => (0xfebd, 4),
        ('ط', _) => (0xfec1, 4),
        ('ظ', _) => (0xfec5, 4),
        ('ع', _) => (0xfec9, 4),
        ('غ', _) => (0xfecd, 4),
        ('ف', _) => (0xfed1, 4),
        ('ق', _) => (0xfed5, 4),
        ('ك', _) => (0xfed9, 4),
        ('ل', _) => (0xfedd, 4),
        ('م', _) => (0xfee1, 4),
        ('ن', _) => (0xfee5, 4),
        ('ه', _) => (0xfee9, 4),
        ('و', _) => (0xfeed, 2),
        ('ى', _) => (0xfeef, 2),
        ('ي', _) => (0xfef1, 4),
        _ => return None,
    })
}

pub(super) fn display(logical: &str) -> String {
    if logical.is_ascii() {
        return logical.to_owned();
    }
    // Keep explicitly wrapped help paragraphs in top-to-bottom order.
    if logical.contains('\n') {
        return logical
            .split('\n')
            .map(display)
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut input = logical.chars().peekable();
    let mut glyphs = Vec::new();
    let mut joined = false;
    while let Some(c) = input.next() {
        let Some((base, count)) = forms(c, input.peek().copied()) else {
            joined = false;
            glyphs.push(c);
            continue;
        };
        if base >= 0xfef5 {
            input.next(); // The lam-alef ligature represents both letters.
        }
        let joins_next = count == 4
            && input
                .peek()
                .is_some_and(|&next| forms(next, None).is_some_and(|(_, forms)| forms > 1));
        let shape = base + u32::from(joined) + 2 * u32::from(joins_next);
        glyphs.push(char::from_u32(shape).unwrap());
        joined = joins_next;
    }

    // Reverse each embedded Latin or numeric run before reversing the whole
    // line. Keep surrounding punctuation and spaces in the Arabic direction.
    for run in glyphs.split_mut(|glyph| !glyph.is_ascii() && *glyph != '×') {
        if let (Some(start), Some(end)) = (
            run.iter().position(char::is_ascii_alphanumeric),
            run.iter()
                .rposition(|c| c.is_ascii_alphanumeric() || *c == '×'),
        ) {
            run[start..=end].reverse();
        }
    }
    glyphs.into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_letters_and_lam_alef_in_visual_order() {
        assert_eq!(
            display("العربية"),
            "\u{fe94}\u{fef4}\u{fe91}\u{feae}\u{fecc}\u{fedf}\u{fe8d}"
        );
        assert_eq!(display("لا"), "\u{fefb}");
        assert_eq!(display("لإ"), "\u{fef9}");
        assert_eq!(display("بلا"), "\u{fefc}\u{fe91}");
        assert_eq!(display("بدء"), "\u{fe80}\u{feaa}\u{fe91}");
    }

    #[test]
    fn keeps_embedded_words_and_digits_readable() {
        assert_eq!(display("Settings"), "Settings");
        assert_eq!(
            display("اختر 2×\nملف NVIDIA"),
            format!("2× {}\nNVIDIA {}", display("اختر"), display("ملف"))
        );
        assert_eq!(
            display("لوحة ButterCap"),
            format!("ButterCap {}", display("لوحة"))
        );
        assert_eq!(display("تصدير CSV"), format!("CSV {}", display("تصدير")));
        assert_eq!(
            display("آخر 10 ثوان"),
            format!("{} 10 {}", display("ثوان"), display("آخر"))
        );
        assert_eq!(
            display("معدل 59.94 FPS."),
            format!(".59.94 FPS {}", display("معدل"))
        );
    }
}
