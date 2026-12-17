#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_builtins::strings::{
    ends_with_fold, equal_fold, equal_fold_with, index_of_fold, last_index_of_fold,
    simple_fold_code_point, starts_with_fold, trim,
};

fn decode_points(units: &[u16]) -> Vec<(u32, usize, usize)> {
    let mut points = Vec::new();
    let mut index = 0;
    while index < units.len() {
        let unit = units[index];
        if (0xD800..=0xDBFF).contains(&unit)
            && index + 1 < units.len()
            && (0xDC00..=0xDFFF).contains(&units[index + 1])
        {
            let high = u32::from(unit) - 0xD800;
            let low = u32::from(units[index + 1]) - 0xDC00;
            points.push((0x1_0000 + (high << 10) + low, index, 2));
            index += 2;
        } else {
            points.push((u32::from(unit), index, 1));
            index += 1;
        }
    }
    points
}

fn folded_points(points: &[(u32, usize, usize)]) -> Vec<u32> {
    points
        .iter()
        .map(|&(point, _, _)| simple_fold_code_point(point))
        .collect()
}

fn find_index(
    haystack: &[(u32, usize, usize)],
    needle: &[u32],
    last: bool,
) -> Option<usize> {
    if needle.is_empty() {
        return Some(if last {
            haystack.last().map_or(0, |&(_, start, width)| start + width)
        } else {
            0
        });
    }
    let folded = folded_points(haystack);
    if needle.len() > folded.len() {
        return None;
    }
    let mut found = None;
    for start in 0..=folded.len() - needle.len() {
        if folded[start..start + needle.len()] == *needle {
            let offset = haystack[start].1;
            if !last {
                return Some(offset);
            }
            found = Some(offset);
        }
    }
    found
}

fn expected_trim(units: &[u16], cut: &[u16]) -> Vec<u16> {
    if cut.is_empty() {
        return units.to_vec();
    }
    let points = decode_points(units);
    let cut_points: Vec<u32> = decode_points(cut).into_iter().map(|(p, _, _)| p).collect();
    let mut start = 0;
    while start < points.len() && cut_points.contains(&points[start].0) {
        start += 1;
    }
    let mut end = points.len();
    while end > start && cut_points.contains(&points[end - 1].0) {
        end -= 1;
    }
    if start >= end {
        return Vec::new();
    }
    let first = points[start].1;
    let last = points[end - 1].1 + points[end - 1].2;
    units[first..last].to_vec()
}

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }
    let units: Vec<u16> = data
        .chunks(2)
        .map(|chunk| {
            if chunk.len() == 2 {
                u16::from_le_bytes([chunk[0], chunk[1]])
            } else {
                u16::from(chunk[0])
            }
        })
        .collect();
    let split = units.len() / 2;
    let left = &units[..split];
    let right = &units[split..];

    let left_points = decode_points(left);
    let right_points = decode_points(right);
    let left_folded = folded_points(&left_points);
    let right_folded = folded_points(&right_points);

    assert_eq!(equal_fold(left, right), left_folded == right_folded);
    let both_ascii = left.iter().all(|&u| u < 0x80) && right.iter().all(|&u| u < 0x80);
    assert_eq!(
        equal_fold_with(left, right, true),
        both_ascii && left_folded == right_folded
    );
    assert_eq!(
        starts_with_fold(left, right),
        left_folded.starts_with(&right_folded)
    );
    assert_eq!(
        ends_with_fold(left, right),
        left_folded.ends_with(&right_folded)
    );
    assert_eq!(
        index_of_fold(left, right, None),
        Ok(find_index(&left_points, &right_folded, false))
    );
    assert_eq!(
        last_index_of_fold(left, right, None),
        Ok(find_index(&left_points, &right_folded, true))
    );
    assert_eq!(trim(left, Some(right)), expected_trim(left, right));
});
