use rune_kit::diff::FileDiff;
use std::ops::Range;

pub(super) fn refine(files: &mut [FileDiff]) {
    for hunk in files.iter_mut().flat_map(|file| &mut file.hunks) {
        for i in 0..hunk.lines.len() {
            let Some(j) = hunk.lines[i].pair.filter(|&j| j > i) else { continue };
            let (left, right) = hunk.lines.split_at_mut(j);
            let (old, new) = (&mut left[i], &mut right[0]);
            let (mut removed, mut added) = rune_headless::diff::word_diff_ranges(&old.text, &new.text);
            if removed.len() == added.len() {
                let (mut x, mut y) = (0, 0);
                for (a, b) in removed.iter_mut().zip(&mut added) {
                    if old.text[x..a.start] != new.text[y..b.start] { break; }
                    (x, y) = (a.end, b.end);
                    trim_common(&old.text, &new.text, a, b);
                }
                removed.retain(|r| !r.is_empty());
                added.retain(|r| !r.is_empty());
            }
            old.changes = removed;
            new.changes = added;
        }
    }
}

fn trim_common(old: &str, new: &str, a: &mut Range<usize>, b: &mut Range<usize>) {
    let common = |(x, y): &(char, char)| x == y;
    let prefix: usize = old[a.clone()].chars().zip(new[b.clone()].chars())
        .take_while(common).map(|(c, _)| c.len_utf8()).sum();
    a.start += prefix;
    b.start += prefix;
    let suffix: usize = old[a.clone()].chars().rev().zip(new[b.clone()].chars().rev())
        .take_while(common).map(|(c, _)| c.len_utf8()).sum();
    a.end -= suffix;
    b.end -= suffix;
}
