use unicode_segmentation::UnicodeSegmentation;

pub const MAX: usize = 2;
pub const MAX_LENGTH: usize = 24;

fn is_invisible(ch: char) -> bool {
    matches!(ch as u32,
        0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x2800 | 0x3164
        | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFF8 | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

fn is_unseen(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(ch as u32, 0x180E | 0xFEFF | 0xE000..=0xF8FF | 0xF0000..=0x10FFFF)
}

fn clean_once(text: &str) -> String {
    let shown: String = text
        .chars()
        .filter(|c| !is_unseen(*c))
        .collect::<String>()
        .to_uppercase()
        .chars()
        .filter(|c| !is_unseen(*c))
        .collect();
    let mut kept = String::new();
    let mut count = 0;
    for cluster in shown.graphemes(true) {
        if count == MAX {
            break;
        }
        let Some(first) = cluster.chars().next() else {
            continue;
        };
        if first.is_control() || (is_invisible(first) && cluster.chars().count() == 1) {
            continue;
        }
        if !cluster.chars().any(|c| !is_invisible(c)) {
            continue;
        }
        if kept.encode_utf16().count() + cluster.encode_utf16().count() > MAX_LENGTH {
            break;
        }
        kept.push_str(cluster);
        count += 1;
    }
    kept
}

pub fn clean_tile_letters(input: &str) -> Option<String> {
    let window: String = input.graphemes(true).take(MAX_LENGTH * 64).collect();
    let mut kept = clean_once(&window);
    for _ in 0..4 {
        let again = clean_once(&kept);
        if again == kept {
            break;
        }
        kept = again;
    }
    (!kept.is_empty()).then_some(kept)
}
